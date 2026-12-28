//! A package's own Rust half, served by the crate host (docs/design/interp-package-rust-half.md,
//! ADR-0031).
//!
//! A hybrid package (a `wj.toml` next to a `Cargo.toml` whose `lib.rs` mounts the generated code)
//! reaches hand-written Rust in two ways: `extern fn`s whose bodies live in `ffi/` (or `src/ffi/`),
//! and `crate::<module>` paths into a Rust module the Cargo `lib.rs` declares. For each such
//! package of the program (the root package and its Windjammer path dependencies) this writes a
//! small library crate, `wj_pkg_<crate>`, that mounts only those hand-written files with `#[path]`,
//! declares the externs as the compiled build does and wraps them in owned Rust functions. The host
//! depends on it and calls the wrappers and module functions like any crate function.

use crate::cli::run::Output;
use crate::interpreter::crate_host::sig::CrateFnSig;
use crate::package::graph::{BuildStep, DepNode, PackageGraph};
use crate::package::own_rust::{
    crate_modules_used, module_files, root_uses, rust_absolute_roots, rust_declared_mods,
    rust_mods, rust_path_roots, wj_use_module, RootUse, RustMod,
};
use crate::package::rust_surface_gen::cfg::{self, Cfg, Env, HostTarget};
use crate::parser::{FunctionDecl, Item, Type};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

mod cargo;
mod half;
mod undeclared;
pub(crate) use undeclared::undeclared_sibling_error;
use cargo::{enabled_features, feature_table, toml_str, written_deps};
use half::{cargo_manifest, ffi_half, gated_off_notes, module_sigs, parse_package};

/// One generated package crate.
pub struct PkgCrate {
    /// Cargo name and directory name under the host's `pkgs/` (`wj_pkg_<crate>`).
    pub dir_name: String,
    pub cargo_toml: String,
    pub lib_rs: String,
    /// Every Rust file the crate mounts (their contents are part of the host key).
    pub inputs: Vec<PathBuf>,
    /// Sibling Windjammer packages whose generated crate (`<dir>/gen`) the host links, because the
    /// Rust half names them.
    pub siblings: Vec<Sibling>,
}

/// A sibling Windjammer package a package's Rust half names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sibling {
    /// The Cargo dependency key: the crate name the Rust writes (`key_types::Key`).
    pub key: String,
    /// The sibling's package directory (canonical).
    pub dir: PathBuf,
}

/// The Rust halves of a program's packages.
#[derive(Default)]
pub struct PkgHalves {
    pub sigs: Vec<CrateFnSig>,
    pub crates: Vec<PkgCrate>,
    /// Functions that cannot cross to the host, with the reason.
    pub skipped: Vec<String>,
    /// Problems in the package sources that the run reports as warnings (a generated file where
    /// Rust belongs).
    pub notes: Vec<String>,
    /// The project's package graph (the one the compiled build generates crates from): every
    /// Windjammer package reached, dependencies before dependents.
    pub steps: Vec<BuildStep>,
}

impl PkgHalves {
    /// Host key input: the generated crates, the contents of every file they mount, and the sources
    /// of the sibling packages they link and of everything those depend on, with the compiler
    /// that generates them.
    pub fn key_text(&self) -> String {
        self.key_text_with(&crate::compiler::incremental::compiler_build_identity())
    }

    /// [`PkgHalves::key_text`] for a compiler identified by `compiler`.
    pub fn key_text_with(&self, compiler: &str) -> String {
        let mut s = String::new();
        let mut linked: Vec<&Path> = Vec::new();
        for c in &self.crates {
            s.push_str(&c.dir_name);
            s.push_str(&c.cargo_toml);
            s.push_str(&c.lib_rs);
            for f in &c.inputs {
                s.push_str(&f.display().to_string());
                s.push_str(&std::fs::read_to_string(f).unwrap_or_default());
            }
            for sib in &c.siblings {
                s.push_str(&sib.key);
                linked.push(&sib.dir);
            }
        }
        if linked.is_empty() {
            return s;
        }
        // a sibling's generated crate is a function of its sources, of the packages it depends on
        // (transitively) and of the compiler
        s.push_str(compiler);
        for step in self.closure(&linked) {
            let (Some(root), Some(src)) = (step.node.root.as_deref(), step.node.source_root())
            else {
                continue;
            };
            s.push_str(&step.dir.display().to_string());
            s.push_str(&crate::cli::dep_gens::source_inputs_hash(root, &src));
        }
        s
    }

    /// The steps of `dirs` and of every package they depend on, in graph order.
    fn closure(&self, dirs: &[&Path]) -> Vec<&BuildStep> {
        let mut wanted: Vec<PathBuf> = dirs.iter().map(|d| d.to_path_buf()).collect();
        for step in self.steps.iter().rev() {
            if wanted.contains(&step.dir) {
                wanted.extend(step.depends_on.iter().cloned());
            }
        }
        self.steps
            .iter()
            .filter(|st| wanted.contains(&st.dir))
            .collect()
    }

    /// Generate the `gen/` crate of every sibling a crate links (and of what those depend on),
    /// before cargo runs. The packages come from the project's own graph, so nothing is
    /// resolved (or written) from a dependency's directory; a sibling that is not part of that
    /// graph is an error.
    pub fn build_siblings(&self, out: Output, note: &mut dyn FnMut(&str)) -> Result<(), String> {
        let wanted: Vec<PathBuf> = self
            .crates
            .iter()
            .flat_map(|c| &c.siblings)
            .map(|s| s.dir.clone())
            .collect();
        if wanted.is_empty() {
            return Ok(());
        }
        if let Some(missing) = wanted
            .iter()
            .find(|d| !self.steps.iter().any(|st| &st.dir == *d))
        {
            return Err(format!(
                "the sibling package {} named by a package's Rust half is not a dependency in this \
                    project's package graph",
                missing.display()
            ));
        }
        crate::cli::dep_gens::build_steps(&self.steps, Some(&wanted), out, note)
            .map_err(|e| format!("building the sibling packages the Rust half names: {e}"))
    }

    /// Write the crates under `host_dir/pkgs/`; returns their `[dependencies]` lines for the host.
    /// Call after `build_siblings`: a sibling is linked as the package its generated
    /// `gen/Cargo.toml` declares.
    pub fn write(&self, host_dir: &Path) -> Result<Vec<String>, String> {
        let mut lines = Vec::new();
        for c in &self.crates {
            let dir = host_dir.join("pkgs").join(&c.dir_name);
            std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
            let mut manifest = c.cargo_toml.clone();
            for sib in &c.siblings {
                manifest.push_str(&sibling_line(sib)?);
            }
            std::fs::write(dir.join("Cargo.toml"), manifest).map_err(|e| e.to_string())?;
            std::fs::write(dir.join("lib.rs"), &c.lib_rs).map_err(|e| e.to_string())?;
            lines.push(format!(
                "{} = {{ path = {} }}",
                c.dir_name,
                toml_str(&format!("pkgs/{}", c.dir_name))
            ));
        }
        Ok(lines)
    }
}

/// The dependency line linking a sibling's generated crate. The package is named as the crate's own
/// `Cargo.toml` names it (the compiled build writes `-` as `_` and prefers `[project].name`), as
/// `Cargo.toml` generation does for a path dependency.
fn sibling_line(sib: &Sibling) -> Result<String, String> {
    let gen = sib.dir.join("gen");
    let manifest = gen.join("Cargo.toml");
    let declared = std::fs::read_to_string(&manifest)
        .map_err(|e| {
            format!(
                "{}: {e} (the sibling `{}` is not generated)",
                manifest.display(),
                sib.key
            )
        })?
        .parse::<toml::Value>()
        .map_err(|e| format!("{}: {e}", manifest.display()))?
        .get("package")
        .and_then(|p| p.get("name"))
        .and_then(|n| n.as_str())
        .map(str::to_string)
        .ok_or_else(|| format!("{}: no [package] name", manifest.display()))?;
    let rename = if declared == sib.key {
        String::new()
    } else {
        format!("package = {}, ", toml_str(&declared))
    };
    // the form the compiled build writes: forward slashes, no `\\?\` prefix, nothing `{:?}` would
    // escape
    let path = crate::cargo_toml::dependency_management::sanitize_path_for_toml(&gen);
    Ok(format!(
        "{} = {{ {rename}path = {} }}\n",
        sib.key,
        toml_str(&path)
    ))
}

/// The packages whose Rust half the program can reach: the root package (named by its library name)
/// and every Windjammer path dependency, `(crate name, package directory)`.
fn packages(project_root: &Path, graph: &PackageGraph) -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    if let Some(name) = crate::module_system::project::own_lib_name(project_root) {
        out.push((name, project_root.to_path_buf()));
    }
    for n in graph
        .declares
        .iter()
        .filter(|n| n.kind == crate::package::graph::DepKind::Windjammer)
    {
        if let Some(root) = n.root.clone() {
            if !out.iter().any(|(_, d)| d == &root) {
                out.push((n.crate_name(), root));
            }
        }
    }
    out
}

/// Is `file` a `mod.rs` the compiled build wrote? The check in front of every mount of a package's
/// Rust: such a file is not hand-written, and it can declare modules that exist only as `.wj`
/// sources.
fn is_build_output(file: &Path) -> bool {
    std::fs::read_to_string(file).is_ok_and(|t| crate::module_system::is_generated_mod_rs(&t))
}

/// The warning for a build output that is not mounted. `lost` says what the run cannot call without
/// it.
fn build_output_note(file: &Path, lost: &str, keep: &str) -> String {
    format!("`{}` is output of the compiled build (its header says so), not hand-written Rust, so {lost}; delete it from the sources or keep the hand-written bodies in {keep}", file.display())
}

/// Every `.rs` file under `dir` (what a mounted module directory may pull in).
fn rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    entries.sort();
    for p in entries {
        if p.is_dir() {
            rs_files(&p, out);
        } else if p.extension().is_some_and(|e| e == "rs") {
            out.push(p);
        }
    }
}

/// The `extern fn` declarations of the parsed programs, first declaration of each name.
fn externs(
    programs: &[&'static crate::parser::Program<'static>],
) -> Vec<&'static FunctionDecl<'static>> {
    fn walk(items: &'static [Item<'static>], out: &mut Vec<&'static FunctionDecl<'static>>) {
        for it in items {
            match it {
                Item::Function { decl, .. } if decl.is_extern => {
                    if !out.iter().any(|d| d.name == decl.name) {
                        out.push(decl);
                    }
                }
                Item::Mod { items, .. } => walk(items, out),
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    for p in programs {
        walk(&p.items, &mut out);
    }
    out
}

fn parse_wj(file: &Path, src: &str) -> Result<&'static crate::parser::Program<'static>, String> {
    let tokens = crate::lexer::Lexer::new(src).tokenize_with_locations();
    let mut parser =
        crate::parser::Parser::new_with_source(tokens, file.display().to_string(), src.to_string());
    let program = parser.parse()?;
    Ok(Box::leak(Box::new(program)))
}

fn is_string(t: &Type) -> bool {
    matches!(t, Type::String) || matches!(t, Type::Custom(n) if n == "string" || n == "String")
}

/// The shim module for `externs`: the declarations as the compiled build writes them (`string` is
/// `FfiString`) and an owned wrapper per extern that converts as the compiled call site does.
fn extern_shims(decls: &[&FunctionDecl<'_>], sigs: &[CrateFnSig]) -> String {
    use crate::interpreter::crate_host::gen::rust_type;
    let ffi = "::windjammer_runtime::ffi";
    let mut raw = String::new();
    let mut wrap = String::new();
    for (d, sig) in decls.iter().zip(sigs) {
        let mut rp = Vec::new();
        let mut wp = Vec::new();
        let mut args = Vec::new();
        for (p, (_, _, w)) in d.parameters.iter().zip(&sig.params) {
            if is_string(&p.type_) {
                rp.push(format!("{}: {ffi}::FfiString", p.name));
                args.push(format!("{ffi}::string_to_ffi({})", p.name));
            } else {
                rp.push(format!("{}: {}", p.name, rust_type(w)));
                args.push(p.name.clone());
            }
            wp.push(format!("{}: {}", p.name, rust_type(w)));
        }
        let str_ret = d.return_type.as_ref().is_some_and(is_string);
        let ret = rust_type(&sig.ret);
        let raw_ret = if str_ret {
            format!("{ffi}::FfiString")
        } else {
            ret.clone()
        };
        raw.push_str(&format!(
            "        pub fn {}({}) -> {raw_ret};\n",
            d.name,
            rp.join(", ")
        ));
        let call = format!("raw::{}({})", d.name, args.join(", "));
        let body = if str_ret {
            format!("{ffi}::ffi_to_string(unsafe {{ {call} }})")
        } else {
            format!("unsafe {{ {call} }}")
        };
        wrap.push_str(&format!(
            "    pub fn {}({}) -> {ret} {{\n        {body}\n    }}\n",
            d.name,
            wp.join(", ")
        ));
    }
    format!("pub mod __wj_extern {{\n    mod raw {{\n        #[allow(improper_ctypes, clashing_extern_declarations)]\n        extern \"C\" {{\n{raw}        }}\n    }}\n{wrap}}}\n")
}

/// The Rust modules the parsed `.wj` programs reach as `crate::<module>` (not from text, so a
/// mention in a comment or a string does not count): `use` items, `use` statements in bodies,
/// `crate::m::f(..)` and `crate::m::S { .. }` paths, in function and method bodies, trait default
/// bodies, `const` / `static` initializers and item macros.
fn wj_wanted_modules(programs: &[&crate::parser::Program<'_>]) -> BTreeSet<String> {
    use crate::check::semantic::{walk_block, walk_expr, Visitor};
    use crate::parser::{Expression, Statement};
    struct Paths(BTreeSet<String>);
    impl Paths {
        fn path(&mut self, name: &str) {
            let segments: Vec<String> = name.split("::").map(str::to_string).collect();
            if segments.len() >= 3 {
                self.0.extend(wj_use_module(&segments));
            }
        }
    }
    impl Visitor for Paths {
        fn stmt(&mut self, s: &Statement<'_>) {
            if let Statement::Use { path, .. } = s {
                self.0.extend(wj_use_module(path));
            }
        }
        fn expr(&mut self, e: &Expression<'_>) {
            match e {
                Expression::Identifier { name, .. } | Expression::StructLiteral { name, .. } => {
                    self.path(name)
                }
                _ => {}
            }
        }
    }
    fn walk(items: &[Item<'_>], out: &mut Paths) {
        for it in items {
            match it {
                Item::Use { path, .. } => out.0.extend(wj_use_module(path)),
                Item::Mod { items, .. } => walk(items, out),
                Item::Function { decl, .. } => walk_block(out, &decl.body),
                Item::Impl { block, .. } => block
                    .functions
                    .iter()
                    .for_each(|f| walk_block(out, &f.body)),
                Item::Trait { decl, .. } => decl
                    .methods
                    .iter()
                    .filter_map(|m| m.body.as_ref())
                    .for_each(|b| walk_block(out, b)),
                Item::Const { value, .. } | Item::Static { value, .. } => walk_expr(out, value),
                Item::Macro { expr, .. } => walk_expr(out, expr),
                _ => {}
            }
        }
    }
    let mut out = Paths(BTreeSet::new());
    for p in programs {
        walk(&p.items, &mut out);
    }
    out.0
}

/// The direct Windjammer dependencies a package declares in its `wj.toml` (`declares`, from the
/// project's package graph) that its mounted Rust files name as a crate (`types::Key`), as
/// siblings. Only a package with no Cargo manifest of its own qualifies: its Rust is the `gen/`
/// crate the compiled build links. A first path segment that names a module of the package itself
/// (`is_local`, or a `mod` the mounted files declare) is that module, not a crate: a local
/// `mod types` next to a dependency named `types` links nothing.
fn rust_siblings(
    declares: &[DepNode],
    inputs: &[PathBuf],
    is_local: &dyn Fn(&str) -> bool,
) -> Vec<Sibling> {
    let declared: BTreeSet<String> = inputs.iter().flat_map(|f| rust_declared_mods(f)).collect();
    // an absolute path (`::types::Key`) names a crate whatever modules the package declares
    let used: BTreeSet<String> = inputs
        .iter()
        .flat_map(|f| rust_path_roots(f))
        .filter(|r| !declared.contains(r) && !is_local(r))
        .chain(inputs.iter().flat_map(|f| rust_absolute_roots(f)))
        .collect();
    let mut out: Vec<Sibling> = Vec::new();
    for n in declares
        .iter()
        .filter(|n| n.kind == crate::package::graph::DepKind::Windjammer)
    {
        let Some(root) = n
            .root
            .clone()
            .filter(|r| r.join("wj.toml").is_file() && !r.join("Cargo.toml").is_file())
        else {
            continue;
        };
        if !used.contains(&n.crate_name()) || out.iter().any(|s| s.key == n.crate_name()) {
            continue;
        }
        out.push(Sibling {
            key: n.crate_name(),
            dir: std::fs::canonicalize(&root).unwrap_or(root),
        });
    }
    out
}

/// The mounts of the Rust modules of one package: the modules the `.wj` sources import, and the
/// closure of the modules those use (`crate::Y`, `super::Y` from a module at the crate root, root
/// `pub use` re-exports), mounted without functions of their own so the module that imports them
/// compiles.
struct Mount<'a> {
    mods: &'a [RustMod],
    root_uses: &'a [RootUse],
    wj_module: &'a dyn Fn(&str) -> bool,
    /// The crates a root `pub use` may name (the dependencies the generated crate carries, `std`,
    /// ..).
    ext_crates: &'a BTreeSet<String>,
    lib_rs: String,
    inputs: Vec<PathBuf>,
    notes: Vec<String>,
    /// The declarations (indexes into `mods`) already mounted: a name may be declared more than
    /// once (one per platform), and every declaration is mounted.
    mounted: BTreeSet<usize>,
    /// Files already taken as inputs, so a file declared twice is scanned once.
    files: BTreeSet<PathBuf>,
    emitted: BTreeSet<usize>,
    /// Mounted files not scanned yet, with their module depth.
    queue: Vec<(PathBuf, usize)>,
}

impl Mount<'_> {
    fn mount_text(m: &RustMod) -> String {
        let cfg: String = m.cfg.iter().map(|c| format!("{c}\n")).collect();
        format!(
            "{cfg}#[path = {:?}]\npub mod {};\n",
            m.file.display().to_string(),
            m.name
        )
    }

    /// Record a mounted module's files (its declared children too) as inputs and queue them for
    /// scanning.
    fn take_files(&mut self, file: &Path) {
        if !self.files.insert(file.to_path_buf()) {
            return;
        }
        let (files, notes) = module_files(file);
        self.notes.extend(notes);
        for (f, depth) in files {
            self.files.insert(f.clone());
            self.inputs.push(f.clone());
            self.queue.push((f, depth));
        }
    }

    /// Mount declaration `i` of `mods`, whose files and uses are then followed.
    fn mount(&mut self, i: usize) {
        if self.mounted.insert(i) {
            let mods = self.mods;
            self.lib_rs.push_str(&Self::mount_text(&mods[i]));
            self.take_files(&mods[i].file);
        }
    }

    fn skipped(&mut self, from: &Path, name: &str, why: &str) {
        self.notes.push(format!(
            "`{}` uses `crate::{name}`, which is {why}, so the host does not \
            mount it and its build may fail",
            from.display()
        ));
    }

    /// `name`, reached as `crate::<name>` from `from` (a Rust file) or from the `.wj` sources
    /// (`None`).
    fn want(&mut self, name: &str, from: Option<&Path>) {
        let skip = |this: &mut Self, why: &str| {
            if let Some(f) = from {
                this.skipped(f, name, why);
            }
        };
        if name == "*" {
            if let Some(f) = from {
                self.notes.push(format!(
                    "`{}` globs the crate root (`use crate::*` or `use \
                    super::*`), so the host cannot tell which modules it needs and mounts none \
                        for it; name them (`use crate::clock::ticks`)",
                    f.display()
                ));
            }
            return;
        }
        if (self.wj_module)(name) {
            return skip(self, "a Windjammer module of the package");
        }
        let mods = self.mods;
        let decls: Vec<usize> = (0..mods.len()).filter(|&i| mods[i].name == name).collect();
        if !decls.is_empty() {
            if name == "ffi" {
                return skip(
                    self,
                    "the package's `ffi` directory, mounted only for its extern fns",
                );
            }
            for i in decls {
                let m = &mods[i];
                if is_build_output(&m.file) {
                    if let Some(f) = from {
                        let lost = format!(
                            "`{}` (which uses `crate::{name}`) may not build in the host",
                            f.display()
                        );
                        self.notes.push(build_output_note(
                            &m.file,
                            &lost,
                            &format!("a Rust module `{name}` without a generated header"),
                        ));
                    }
                    continue;
                }
                self.mount(i);
            }
            return;
        }
        // a name the library root re-exports (`pub use error::Error;`): the host root re-exports it
        // too
        let named: Vec<usize> = (0..self.root_uses.len())
            .filter(|&i| self.root_uses[i].name == name)
            .collect();
        let wanted = if named.is_empty() {
            // a glob re-export (`pub use error::*;`) may provide it, or it is an item of `lib.rs`:
            // the note stays
            skip(
                self,
                "an item of the library root itself (or of a glob re-export of it), not a module",
            );
            (0..self.root_uses.len())
                .filter(|&i| self.root_uses[i].glob)
                .collect()
        } else {
            named
        };
        for i in wanted {
            let r = self.root_uses[i].clone();
            let Some(first) = r.path.first().cloned() else {
                continue;
            };
            let prefix = if mods.iter().any(|m| m.name == first) {
                "crate::"
            } else if self.ext_crates.contains(&first) {
                "::"
            } else {
                if let Some(f) = from {
                    let what = if (self.wj_module)(&first) {
                        "a Windjammer module of the package, which the host does not have"
                    } else {
                        "neither a Rust module of the package nor a dependency the host carries"
                    };
                    let note = format!(
                        "the library root re-exports `{}` from `{first}`, which is \
                        {what}, so `{}` (which uses `crate::{}`) may not build in the host",
                        r.name,
                        f.display(),
                        r.name
                    );
                    if !self.notes.contains(&note) {
                        self.notes.push(note);
                    }
                }
                continue;
            };
            if self.emitted.insert(i) {
                let cfg: String = r.cfg.iter().map(|c| format!("{c}\n")).collect();
                let target = r.path.join("::");
                let line = match (r.glob, r.path.last()) {
                    (true, _) => format!("{cfg}pub use {prefix}{target}::*;\n"),
                    (false, Some(last)) if *last != r.name => {
                        format!("{cfg}pub use {prefix}{target} as {};\n", r.name)
                    }
                    _ => format!("{cfg}pub use {prefix}{target};\n"),
                };
                self.lib_rs.push_str(&line);
            }
            if prefix == "crate::" {
                self.want(&first, from);
            }
        }
    }

    /// Scan every queued file for the modules it uses until nothing new is mounted.
    fn close(&mut self) {
        while let Some((file, depth)) = self.queue.pop() {
            for name in crate_modules_used(&file, depth) {
                self.want(&name, Some(&file));
            }
        }
    }
}

fn package_half(
    krate: &str,
    dir: &Path,
    declares: &[DepNode],
    host: &HostTarget,
    out: &mut PkgHalves,
) {
    let Ok(cargo_text) = std::fs::read_to_string(dir.join("Cargo.toml")) else {
        return;
    };
    let Ok(cargo) = cargo_text.parse::<toml::Value>() else {
        return;
    };
    let lib_rel = cargo
        .get("lib")
        .and_then(|l| l.get("path"))
        .and_then(|p| p.as_str())
        .unwrap_or("src/lib.rs")
        .to_string();
    let lib = dir.join(&lib_rel);
    let parsed = parse_package(dir, out);
    let programs_all: Vec<&crate::parser::Program<'_>> =
        parsed.iter().map(|(_, p, _)| *p).collect();
    let wanted = wj_wanted_modules(&programs_all);
    let src_root = if dir.join("src").is_dir() {
        dir.join("src")
    } else {
        dir.to_path_buf()
    };
    let dir_name = format!("wj_pkg_{krate}");
    let mut lib_rs = String::from("// generated by wj (crate host: a package's own Rust half). Do not edit.\n#![allow(dead_code, unused_imports, unused_variables, non_snake_case, clippy::all)]\n");
    let mut sigs = Vec::new();
    let all_modules = rust_mods(&lib);
    // the features the generated Cargo.toml writes, and the ones its default features turn on
    let written = written_deps(dir, &cargo);
    let feature_table = feature_table(&cargo, &written);
    let features = enabled_features(&cargo, &written);
    let env = Env {
        features: &features,
        target: host.get(),
    };
    let ext_crates: BTreeSet<String> = ["std", "core", "alloc"]
        .into_iter()
        .map(String::from)
        .chain(written.keys().map(|n| n.replace('-', "_")))
        .collect();
    let lib_uses = root_uses(&lib);
    let is_wj_module = |module: &str| {
        src_root.join(format!("{module}.wj")).is_file()
            || src_root.join(module).join("mod.wj").is_file()
    };
    let mut mount = Mount {
        mods: &all_modules,
        root_uses: &lib_uses,
        wj_module: &is_wj_module,
        ext_crates: &ext_crates,
        lib_rs: String::new(),
        inputs: Vec::new(),
        notes: Vec::new(),
        mounted: BTreeSet::new(),
        files: BTreeSet::new(),
        emitted: BTreeSet::new(),
        queue: Vec::new(),
    };
    // Rust modules the `.wj` sources import as `crate::X` (a Windjammer module of that name wins)
    let mut sig_decls: BTreeSet<(String, PathBuf)> = BTreeSet::new();
    let mut gated_off: Vec<(&RustMod, Cfg)> = Vec::new();
    let mut seeded: BTreeSet<&str> = BTreeSet::new();
    for (idx, m) in all_modules.iter().enumerate() {
        let (module, file) = (&m.name, &m.file);
        if module == "ffi" || is_wj_module(module) || !wanted.contains(module) {
            continue;
        }
        let Some(parent) = file.parent() else {
            continue;
        };
        if is_build_output(file) {
            let lost = format!(
                "the interpreter cannot call the functions of `crate::{module}` in `{krate}`"
            );
            out.notes.push(build_output_note(
                file,
                &lost,
                &format!("a Rust module `{module}` without a generated header"),
            ));
            continue;
        }
        // compiled out by its own gate (a feature that is not on, another platform), or a gate the
        // host cannot decide: either way no signatures. The declaration is still mounted,
        // gated as written, so its files and uses are followed.
        let gate = cfg::of_lines(&m.cfg, env);
        if gate != Cfg::On {
            gated_off.push((m, gate));
            mount.mount(idx);
            continue;
        }
        seeded.insert(module);
        // a file declared twice (a gate each) has its signatures written once
        if !sig_decls.insert((module.clone(), file.clone())) {
            mount.mount(idx);
            continue;
        }
        let Some(found) = module_sigs(krate, &dir_name, module, file, parent, &features, out)
        else {
            continue;
        };
        sigs.extend(found);
        mount.mount(idx);
    }
    gated_off_notes(&gated_off, &seeded, krate, out);
    // names the `.wj` sources import that the library root re-exports (`crate::Error`)
    for name in &wanted {
        if !all_modules.iter().any(|m| &m.name == name) {
            mount.want(name, None);
        }
    }
    // Rust modules the mounted ones use as `crate::Y` (and so on), decided from the parsed Rust
    // items
    mount.close();
    let Mount {
        lib_rs: mounts,
        mut inputs,
        notes: mount_notes,
        ..
    } = mount;
    lib_rs.push_str(&mounts);
    out.notes.extend(mount_notes);
    let ffi = ffi_half(krate, dir, &dir_name, &parsed, out);
    lib_rs.push_str(&ffi.lib_rs);
    inputs.extend(ffi.inputs);
    sigs.extend(ffi.sigs);
    if sigs.is_empty() {
        return;
    }
    let mut sources: Vec<String> = inputs
        .iter()
        .filter_map(|f| std::fs::read_to_string(f).ok())
        .collect();
    sources.push(lib_rs.clone());
    let cargo_toml = cargo_manifest(dir, &dir_name, &cargo, &feature_table, &sources);
    // the host links the sibling's generated crate itself unless the package's own Cargo manifest
    // already names it (in `[dependencies]` or in a `[target.*.dependencies]` table)
    let named: BTreeSet<String> = written_deps(dir, &cargo)
        .keys()
        .map(|k| k.replace('-', "_"))
        .collect();
    let is_local = |name: &str| all_modules.iter().any(|m| m.name == name) || is_wj_module(name);
    let siblings: Vec<Sibling> = rust_siblings(declares, &inputs, &is_local)
        .into_iter()
        .filter(|sib| !named.contains(&sib.key))
        .collect();
    out.sigs.extend(sigs);
    out.crates.push(PkgCrate {
        dir_name,
        cargo_toml,
        lib_rs,
        inputs,
        siblings,
    });
}

/// The Rust halves of the packages of the program rooted at `project_root`. The packages and what
/// each declares come from the project's package graph (what the compiled build uses), never from
/// resolving a dependency on its own.
pub fn collect(project_root: &Path) -> PkgHalves {
    let (mut out, host) = (PkgHalves::default(), HostTarget::default());
    let graph = match crate::package::graph::package_graph(project_root, false) {
        Ok(g) => g,
        Err(e) => {
            out.notes.push(format!(
                "the package graph of `{}` cannot be resolved ({e}), so only \
                the project's own Rust half is served: no dependency package's Rust half, and no \
                    sibling package is linked",
                project_root.display()
            ));
            PackageGraph {
                declares: Vec::new(),
                depends_on: Vec::new(),
                steps: Vec::new(),
            }
        }
    };
    let canon = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    for (krate, dir) in packages(project_root, &graph) {
        let declares: &[DepNode] = if canon(&dir) == canon(project_root) {
            &graph.declares
        } else {
            graph
                .steps
                .iter()
                .find(|st| st.dir == canon(&dir))
                .map(|st| st.declares.as_slice())
                .unwrap_or(&[])
        };
        package_half(&krate, &dir, declares, &host, &mut out);
    }
    out.steps = graph.steps;
    out
}

#[cfg(test)]
mod tests;
