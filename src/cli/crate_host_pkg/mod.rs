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

use crate::cargo_toml::dependency_management::toml_str;
use crate::cli::run::Output;
use crate::interpreter::crate_host::sig::{crate_fn_sig_in, CrateFnSig, Opaque, Pass};
use crate::interpreter::host_bridge::ExternSig;
use crate::package::graph::{BuildStep, DepNode, PackageGraph};
use crate::package::own_rust::{
    crate_modules_used, module_files, root_uses, rust_absolute_roots, rust_declared_mods,
    rust_mods, rust_path_roots, wj_files, wj_use_module, RootUse, RustMod,
};
use crate::package::rust_surface_gen::cfg::{self, Cfg, Env, HostTarget};
use crate::parser::{FunctionDecl, Item, Type};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

mod link;
use link::Half;

/// One generated package crate.
pub struct PkgCrate {
    /// Cargo name and directory name under the host's `pkgs/` (`wj_pkg_<crate>`).
    pub dir_name: String,
    pub cargo_toml: String,
    pub lib_rs: String,
    /// The build script: `env!("CARGO_MANIFEST_DIR")` in the mounted files names the package they
    /// belong to, as in the package's own build.
    pub build_rs: String,
    /// Every Rust file the crate mounts (their contents are part of the host key).
    pub inputs: Vec<PathBuf>,
    /// Sibling Windjammer packages whose generated crate (`<dir>/gen`) the host links, because the
    /// Rust half names them.
    pub siblings: Vec<Sibling>,
    /// The package directory (canonical).
    pub pkg_dir: PathBuf,
}

/// One `extern fn` declaration of a package's `.wj` code.
pub struct DeclaredExtern {
    pub name: String,
    /// The crate name of the package it belongs to.
    pub krate: String,
    /// The file that declares it.
    pub file: PathBuf,
    /// Its signature, when every type can cross a C call; `None` means only a package's `ffi` can
    /// serve it.
    pub sig: Option<ExternSig>,
}

/// An `ffi/mod.rs` the compiled build wrote.
struct BuiltFfi {
    krate: String,
    mod_rs: PathBuf,
    /// The C symbols the Rust files beside it define.
    defs: BTreeSet<String>,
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
    /// Manifest errors (WJ0221, a `Cargo.toml` that cannot be read, a Rust file that does not
    /// parse, an unresolved graph): the load stops.
    pub problems: Vec<String>,
    /// What the interpreter cannot serve, each a warning with its reason: an `extern fn` nothing
    /// defines (W0021), a generated file where hand-written Rust belongs, a module compiled
    /// out. The load goes on; a call into one traps if it runs.
    pub unserved: Vec<String>,
    /// Every `extern fn` the packages' `.wj` code declares.
    pub declared: Vec<DeclaredExtern>,
    /// Every C symbol the packages' `ffi` code defines (`extern "C" fn` items).
    pub defined: BTreeSet<String>,
    /// Some package has an `ffi` module (the program has a Rust half to check the declarations
    /// against).
    pub ffi_seen: bool,
    /// The `ffi` modules that are build output and so are not mounted: what they define is not in
    /// `defined`.
    built_ffi: Vec<BuiltFfi>,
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
            s.push_str(&c.build_rs);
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
    ///
    /// Every host builds in one target directory, and Cargo tells packages apart by name, version
    /// and the path inside the host. Two projects with a package of one name would so take each
    /// other's compiled Rust, when the second writes its files before the first has finished
    /// building. The version therefore stands for the contents.
    pub fn write(&self, host_dir: &Path) -> Result<Vec<String>, String> {
        let mut contents: u64 = 0xcbf29ce484222325;
        super::crate_host_build::fnv(&mut contents, self.key_text().as_bytes());
        let version = format!("version = \"0.0.0-h{contents:016x}\"\n");
        let mut lines = Vec::new();
        for c in &self.crates {
            let dir = host_dir.join("pkgs").join(&c.dir_name);
            std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
            // `collect` reports this as a load problem; a crate made otherwise is checked here
            check_dependency_keys(c)?;
            let mut linked = String::from(DEPENDENCIES);
            for sib in &c.siblings {
                linked.push_str(&sibling_line(sib)?);
            }
            let manifest = c.cargo_toml.replacen(DEPENDENCIES, &linked, 1).replacen(
                "version = \"0.0.0\"\n",
                &version,
                1,
            );
            // what is written is what Cargo reads: a line that does not parse stops here and names
            // the crate, not as a Cargo error about the host
            if let Err(e) = manifest.parse::<toml::Value>() {
                return Err(format!(
                    "the Cargo.toml written for package crate `{}` does not parse: {e}",
                    c.dir_name
                ));
            }
            std::fs::write(dir.join("Cargo.toml"), manifest).map_err(|e| e.to_string())?;
            std::fs::write(dir.join("lib.rs"), &c.lib_rs).map_err(|e| e.to_string())?;
            std::fs::write(dir.join("build.rs"), &c.build_rs).map_err(|e| e.to_string())?;
            lines.push(format!(
                "{} = {{ path = {} }}",
                c.dir_name,
                toml_str(&format!("pkgs/{}", c.dir_name))
            ));
        }
        Ok(lines)
    }
}

/// Where the dependency lines of a generated `Cargo.toml` start: before its target and feature
/// tables.
const DEPENDENCIES: &str = "\n[dependencies]\n";

/// The dependencies of crate `c` are named by distinct keys: its Cargo dependencies, its `link`
/// lines on sibling crates and its gen siblings (`sibling_line`). A key two of them share is an
/// error naming the crate and the key, never a second entry.
fn check_dependency_keys(c: &PkgCrate) -> Result<(), String> {
    let in_crate = |e: String| format!("package crate `{}`: {e}", c.dir_name);
    let mut keys = dependency_keys(&c.cargo_toml).map_err(in_crate)?;
    for sib in &c.siblings {
        if !keys.insert(sib.key.clone()) {
            return Err(in_crate(shared_key(&sib.key)));
        }
    }
    Ok(())
}

/// The keys of the `[dependencies]` lines of a generated `Cargo.toml`: its Cargo dependencies and
/// the `link` lines on sibling crates. A key two lines share is an error, never a second entry.
fn dependency_keys(cargo_toml: &str) -> Result<BTreeSet<String>, String> {
    let mut keys = BTreeSet::new();
    let Some((_, rest)) = cargo_toml.split_once(DEPENDENCIES) else {
        return Ok(keys);
    };
    // each dependency is one `key = ..` line, up to the next table
    let lines = rest.split("\n[").next().unwrap_or_default().lines();
    for line in lines.filter(|l| !l.trim().is_empty()) {
        let entry = line
            .parse::<toml::Table>()
            .map_err(|e| format!("the dependency line `{line}` does not parse: {e}"))?;
        for key in entry.keys() {
            if !keys.insert(key.clone()) {
                return Err(shared_key(key));
            }
        }
    }
    Ok(keys)
}

fn shared_key(key: &str) -> String {
    format!(
        "the Cargo dependency `{key}` and the sibling package the Rust half names as `{key}` share \
            a key; rename one of them"
    )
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
/// and every Windjammer package its dependency graph holds, direct or not, `(crate name, package
/// directory)`. It is the graph the compiled build and the interpreter's loader use, so a package
/// whose `.wj` code is loaded is never left out here.
fn packages(project_root: &Path, graph: &PackageGraph) -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    if let Some(name) = crate::module_system::project::own_lib_name(project_root) {
        out.push((name, project_root.to_path_buf()));
    }
    for s in &graph.steps {
        let root = s.node.root.clone().unwrap_or_else(|| s.dir.clone());
        if !out.iter().any(|(_, d)| d == &root) {
            out.push((s.node.crate_name(), root));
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

/// A TOML value written inline (`{ path = "..", features = [..] }`).
fn inline(v: &toml::Value) -> String {
    match v {
        toml::Value::String(s) => toml_str(s),
        toml::Value::Integer(i) => i.to_string(),
        toml::Value::Float(f) => f.to_string(),
        toml::Value::Boolean(b) => b.to_string(),
        toml::Value::Datetime(d) => d.to_string(),
        toml::Value::Array(a) => {
            format!("[{}]", a.iter().map(inline).collect::<Vec<_>>().join(", "))
        }
        toml::Value::Table(t) => format!(
            "{{ {} }}",
            t.iter()
                .map(|(k, v)| format!("{k} = {}", inline(v)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

/// Is the Cargo dependency `name` one the generated crate does not carry: a Windjammer package (its
/// Rust is generated; the host links it from the sibling's generated manifest, never from this
/// line) or `windjammer-runtime` (replaced by this compiler's runtime)? "A Windjammer package" is
/// the rule WJ0221 uses (`cargo_edges::windjammer_link`), so a `path = "../sib/build"` entry is one
/// too.
fn dep_dropped(pkg_dir: &Path, name: &str, spec: &toml::Value) -> bool {
    name == "windjammer-runtime"
        || crate::package::cargo_edges::windjammer_link(pkg_dir, spec).is_some()
}

/// The lines of one Cargo dependency table for the generated crate: paths absolute, Windjammer
/// packages left out (their Rust is generated), `windjammer-runtime` left out (replaced by this
/// compiler's runtime).
fn table_lines(pkg_dir: &Path, deps: &toml::Table) -> Vec<String> {
    let mut lines = Vec::new();
    for (name, spec) in deps {
        if dep_dropped(pkg_dir, name, spec) {
            continue;
        }
        let mut spec = spec.clone();
        if let Some(t) = spec.as_table_mut() {
            if let Some(p) = t
                .get("path")
                .and_then(|p| p.as_str())
                .map(|p| pkg_dir.join(p))
            {
                let abs = std::fs::canonicalize(&p).unwrap_or(p);
                t.insert(
                    "path".into(),
                    toml::Value::String(abs.display().to_string()),
                );
            }
        }
        lines.push(format!("{name} = {}", inline(&spec)));
    }
    lines
}

/// The package's `[target.<key>.dependencies]` tables for the generated crate: `(key, lines)`.
fn target_dependencies(pkg_dir: &Path, cargo: &toml::Value) -> Vec<(String, Vec<String>)> {
    let Some(targets) = cargo.get("target").and_then(|t| t.as_table()) else {
        return Vec::new();
    };
    targets
        .iter()
        .filter_map(|(key, t)| {
            Some((
                key.clone(),
                table_lines(pkg_dir, t.get("dependencies")?.as_table()?),
            ))
        })
        .filter(|(_, lines)| !lines.is_empty())
        .collect()
}

/// The dependencies the generated Cargo.toml writes (`[dependencies]` and the target tables), with
/// whether each is optional.
fn written_deps(pkg_dir: &Path, cargo: &toml::Value) -> BTreeMap<String, bool> {
    let tables = cargo
        .get("dependencies")
        .and_then(|d| d.as_table())
        .into_iter()
        .chain(
            cargo
                .get("target")
                .and_then(|t| t.as_table())
                .into_iter()
                .flat_map(|t| t.values().filter_map(|t| t.get("dependencies")?.as_table())),
        );
    let mut out = BTreeMap::new();
    for deps in tables {
        for (name, spec) in deps
            .iter()
            .filter(|(n, spec)| !dep_dropped(pkg_dir, n, spec))
        {
            let optional = spec
                .get("optional")
                .and_then(|o| o.as_bool())
                .unwrap_or(false);
            out.insert(name.clone(), optional);
        }
    }
    out
}

/// The `windjammer-runtime` dependency line: this compiler's runtime at `rt` with the features the
/// sources need.
fn runtime_line<S: AsRef<str>>(rt: &Path, feats: &[S]) -> String {
    let feats = feats
        .iter()
        .map(|f| toml_str(f.as_ref()))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "windjammer-runtime = {{ path = {}, default-features = false, features = [{feats}] }}",
        toml_str(&rt.display().to_string())
    )
}

/// The package's Cargo `[dependencies]` for the generated crate (see `table_lines`), and this
/// compiler's runtime when the sources use it.
fn dependency_lines(pkg_dir: &Path, cargo: &toml::Value, sources: &[String]) -> Vec<String> {
    let mut lines = cargo
        .get("dependencies")
        .and_then(|d| d.as_table())
        .map(|d| table_lines(pkg_dir, d))
        .unwrap_or_default();
    if sources.iter().any(|s| s.contains("windjammer_runtime")) {
        let rt = crate::cargo_toml::dependency_management::find_windjammer_runtime_path_with(None);
        let map = crate::cargo_toml::runtime_features::FeatureMap::load(&rt);
        let feats = crate::cargo_toml::runtime_features::runtime_features(
            map.as_ref(),
            sources.iter().map(|s| s.as_str()),
        );
        lines.push(runtime_line(&rt, &feats));
    }
    lines
}

/// The features the host crate has on: the closure of `default` over the allowlisted feature table.
/// `x/f` on an optional dependency `x` also enables `x` (its implicit feature), unless some feature
/// names `dep:x` (then `x` is no feature) or the entry is the weak `x?/f`.
fn enabled_features(cargo: &toml::Value, written: &BTreeMap<String, bool>) -> BTreeSet<String> {
    let table = feature_table(cargo, written);
    crate::package::rust_surface_gen::locate::enabled_closure(
        vec!["default".to_string()],
        &table,
        |d| written.get(d) == Some(&true),
    )
}

/// The package's `[features]` as the generated Cargo.toml writes them: only what refers to a
/// feature of the table or to a dependency the generated Cargo.toml writes (`dep:x`, `x/f`, `x?/f`,
/// a bare `x` that is an optional dependency's implicit feature) is kept, so the manifest never
/// names what is not there.
fn feature_table(
    cargo: &toml::Value,
    written: &BTreeMap<String, bool>,
) -> BTreeMap<String, Vec<String>> {
    let Some(features) = cargo.get("features").and_then(|f| f.as_table()) else {
        return BTreeMap::new();
    };
    let entries = |v: &toml::Value| -> Vec<String> {
        v.as_array()
            .into_iter()
            .flatten()
            .filter_map(|e| e.as_str().map(str::to_string))
            .collect()
    };
    // an optional dependency named by `dep:x` anywhere has no implicit feature `x`
    let explicit: BTreeSet<String> = features
        .values()
        .flat_map(entries)
        .filter_map(|e| e.strip_prefix("dep:").map(str::to_string))
        .collect();
    features
        .iter()
        .map(|(name, v)| {
            let kept = entries(v)
                .into_iter()
                .filter(|e| match e.split_once('/') {
                    Some((dep, _)) => written.contains_key(dep.trim_end_matches('?')),
                    None => match e.strip_prefix("dep:") {
                        Some(dep) => written.get(dep) == Some(&true),
                        None => {
                            features.contains_key(e)
                                || (written.get(e) == Some(&true) && !explicit.contains(e))
                        }
                    },
                })
                .collect();
            (name.clone(), kept)
        })
        .collect()
}

/// `name = [..]` lines for a feature table.
fn feature_lines(table: &BTreeMap<String, Vec<String>>) -> Vec<String> {
    table
        .iter()
        .map(|(name, entries)| {
            let key = if name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
            {
                name.clone()
            } else {
                toml_str(name)
            };
            let entries: Vec<String> = entries.iter().map(|e| toml_str(e)).collect();
            format!("{key} = [{}]", entries.join(", "))
        })
        .collect()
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
    use crate::check::visit::{walk_block, walk_expr, Visitor};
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
/// siblings to link as the `gen/` crate the compiled build links. One with a Cargo manifest of its
/// own is not among them: its Rust half is a crate of this host (`link`). A first path segment that
/// names a module of the package itself (`is_local`, or a `mod` the mounted files declare) is that module, not a crate: a local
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
    let mut gen: Vec<Sibling> = Vec::new();
    for n in declares
        .iter()
        .filter(|n| n.kind == crate::package::graph::DepKind::Windjammer)
    {
        let Some(root) = n.root.clone().filter(|r| r.join("wj.toml").is_file()) else {
            continue;
        };
        let key = n.crate_name();
        if !used.contains(&key)
            || root.join("Cargo.toml").is_file()
            || gen.iter().any(|s| s.key == key)
        {
            continue;
        }
        gen.push(Sibling {
            key,
            dir: std::fs::canonicalize(&root).unwrap_or(root),
        });
    }
    gen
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
    /// Mount `ffi` like any module (a sibling uses it), not only for the package's extern fns.
    ffi: bool,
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
            if name == "ffi" && !self.ffi {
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
            self.reexport(i, from);
        }
    }

    /// Write re-export `i` of `root_uses` into the host root and mount the module it starts in.
    fn reexport(&mut self, i: usize, from: Option<&Path>) {
        let mods = self.mods;
        let r = self.root_uses[i].clone();
        let Some(first) = r.path.first().cloned() else {
            return;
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
            return;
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

    /// Scan every queued file for the modules it uses until nothing new is mounted.
    fn close(&mut self) {
        while let Some((file, depth)) = self.queue.pop() {
            for name in crate_modules_used(&file, depth) {
                self.want(&name, Some(&file));
            }
        }
    }
}

/// The signatures the interpreter can call in the Rust module `module` (`file`, in `parent`) of
/// `krate`, from its generated surface, each called through the host crate `dir_name`. `None` (and
/// a skip note) when no surface can be generated for it.
fn module_sigs(
    krate: &str,
    dir_name: &str,
    module: &str,
    file: &Path,
    parent: &Path,
    features: &BTreeSet<String>,
    out: &mut PkgHalves,
) -> Option<Vec<CrateFnSig>> {
    let mut sigs = Vec::new();
    let source = crate::package::rust_surface_gen::CrateSource {
        name: krate.to_string(),
        package: krate.to_string(),
        version: "0.0.0".into(),
        dir: parent.to_path_buf(),
        lib: file
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default(),
        features: features.clone(),
    };
    let generated = match crate::package::rust_surface_gen::generate(&source) {
        Ok(g) => g,
        Err(e) => {
            out.skipped
                .push(format!("`crate::{module}` of `{krate}`: {e}"));
            return None;
        }
    };
    let text = crate::package::rust_surface_gen::render(
        &generated,
        crate::package::rust_surface_gen::Mode::Cache,
        None,
    );
    let surface = crate::package::rust_surface::parse_surface(krate, file.to_path_buf(), text);
    let bytes = crate::interpreter::crate_host::sig::byte_monomorphs(&surface.text);
    let scope = Opaque {
        krate,
        ..Opaque::default()
    };
    for f in &surface.fns {
        match crate_fn_sig_in(&scope, f) {
            Ok(mut sig) => {
                if let Some((_, names)) = bytes.iter().find(|(n, _)| *n == sig.name) {
                    sig.bytes_or_str = sig
                        .params
                        .iter()
                        .enumerate()
                        .filter(|(_, (p, _, _))| names.contains(p))
                        .map(|(i, _)| i)
                        .collect();
                }
                sig.call = Some(format!("::{dir_name}::{module}::{}", sig.name));
                sig.name = format!("{module}::{}", sig.name);
                sigs.push(sig);
            }
            Err(why) => out.skipped.push(why),
        }
    }
    Some(sigs)
}

/// The `Cargo.toml` of the generated crate `dir_name` for the package in `dir` (its parsed
/// manifest `cargo`): its dependencies, `links` to sibling packages, target dependencies and
/// allowlisted features. `root` is the package's own library root when the crate builds it as it is.
fn crate_manifest(
    dir_name: &str,
    dir: &Path,
    cargo: &toml::Value,
    sources: &[String],
    feature_table: &BTreeMap<String, Vec<String>>,
    root: Option<&Path>,
    links: Vec<String>,
) -> String {
    // a library root used as it is keeps the edition it was written for
    let edition = cargo
        .get("package")
        .and_then(|p| p.get("edition"))
        .and_then(|e| e.as_str())
        .filter(|_| root.is_some())
        .unwrap_or("2021");
    let lib = root.map_or("lib.rs".to_string(), |r| r.display().to_string());
    let mut cargo_toml = format!(
        "[package]\nname = {}\nversion = \"0.0.0\"\nedition = {}\n\
        publish = false\nbuild = \"build.rs\"\n\n[lib]\npath = {}\n{DEPENDENCIES}",
        toml_str(dir_name),
        toml_str(edition),
        toml_str(&lib)
    );
    for line in dependency_lines(dir, cargo, sources)
        .into_iter()
        .chain(links)
    {
        cargo_toml.push_str(&line);
        cargo_toml.push('\n');
    }
    for (key, lines) in target_dependencies(dir, cargo) {
        cargo_toml.push_str(&format!("\n[target.{}.dependencies]\n", toml_str(&key)));
        for line in lines {
            cargo_toml.push_str(&line);
            cargo_toml.push('\n');
        }
    }
    if !feature_table.is_empty() {
        cargo_toml.push_str("\n[features]\n");
        for line in feature_lines(feature_table) {
            cargo_toml.push_str(&line);
            cargo_toml.push('\n');
        }
    }
    cargo_toml
}

fn package_half(krate: &str, dir: &Path, host: &HostTarget, out: &mut PkgHalves) -> Option<Half> {
    let cargo_text = std::fs::read_to_string(dir.join("Cargo.toml")).ok()?;
    // a `Cargo.toml` that does not parse is reported by the WJ0221 check
    // (`cargo_edges::undeclared`), which stops the load
    let cargo = cargo_text.parse::<toml::Value>().ok()?;
    let mut half = Half::new(format!("wj_pkg_{krate}"), dir.to_path_buf(), cargo);
    let cargo = half.cargo.clone();
    let lib = half.library_root();
    // every `.wj` is parsed once; one that does not parse (a fixture, on purpose) is a note, not an
    // error
    let mut parsed: Vec<(PathBuf, &'static crate::parser::Program<'static>, bool)> = Vec::new();
    for f in wj_files(dir) {
        let Ok(src) = std::fs::read_to_string(&f) else {
            continue;
        };
        match parse_wj(&f, &src) {
            Ok(p) => parsed.push((f, p, src.contains("extern"))),
            Err(e) => out.unserved.push(format!(
                "`{}` does not parse ({e}), so the `crate::` modules it names are not mounted",
                f.display()
            )),
        }
    }
    let programs_all: Vec<&crate::parser::Program<'_>> =
        parsed.iter().map(|(_, p, _)| *p).collect();
    let wanted = wj_wanted_modules(&programs_all);
    let dir_name = half.dir_name.clone();
    let mut sigs = Vec::new();
    let all_modules = rust_mods(&lib);
    // the features the generated Cargo.toml writes, and the ones its default features turn on
    let written = written_deps(dir, &cargo);
    let features = enabled_features(&cargo, &written);
    let env = Env {
        features: &features,
        target: host.get(),
    };
    let ext_crates = external_crates(&written);
    let lib_uses = root_uses(&lib);
    let is_wj_module = |module: &str| is_wj_module(dir, module);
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
        ffi: false,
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
            out.unserved.push(build_output_note(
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
    // a module no declaration of which is compiled in has no functions the interpreter can call
    for (m, gate) in gated_off
        .iter()
        .filter(|(m, _)| !seeded.contains(m.name.as_str()))
    {
        let why = match gate {
            Cfg::Unknown(w) => format!(
                "its gate `{w}` cannot be decided for the host (it depends \
                on something other than the default features and the target), so no signatures \
                    are made for it"
            ),
            _ => "it is compiled out of the host (its default features and the target of this \
                machine turn it off)"
                .to_string(),
        };
        let note = format!(
            "`crate::{}` of `{krate}` ({}): {why}, so the interpreter cannot call its functions",
            m.name,
            m.cfg.join(" ")
        );
        if !out.unserved.contains(&note) {
            out.unserved.push(note);
        }
    }
    // names the `.wj` sources import that the library root re-exports (`crate::Error`)
    for name in &wanted {
        if !all_modules.iter().any(|m| &m.name == name) {
            mount.want(name, None);
        }
    }
    // Rust modules the mounted ones use as `crate::Y` (and so on), decided from the parsed Rust
    // items
    mount.close();
    out.unserved.append(&mut mount.notes);
    half.take(mount);
    // `extern fn`s whose bodies the package's `ffi` directory provides (the compiled test build
    // mounts the same one)
    let ffi_dir = [dir.join("ffi"), dir.join("src").join("ffi")]
        .into_iter()
        .find(|d| d.join("mod.rs").is_file());
    // every `extern fn` this package declares: `collect` warns about the ones nothing serves, once
    // every `ffi` is read
    let programs: Vec<&'static crate::parser::Program<'static>> = parsed
        .iter()
        .filter(|(_, _, ext)| *ext)
        .map(|(_, p, _)| *p)
        .collect();
    for (file, program, _) in parsed.iter().filter(|(_, _, ext)| *ext) {
        for d in externs(&[*program]) {
            out.declared.push(DeclaredExtern {
                name: d.name.clone(),
                krate: krate.to_string(),
                file: file.clone(),
                sig: ExternSig::of_decl(d),
            });
        }
    }
    out.ffi_seen |= ffi_dir.is_some();
    let built = |d: &PathBuf| is_build_output(&d.join("mod.rs"));
    if let Some(ffi_dir) = ffi_dir.as_ref().filter(|d| built(d)) {
        // never mounted, so what its files define is not served; `undefined_externs` says so once
        // every `ffi` is read
        let mut paths = Vec::new();
        rs_files(ffi_dir, &mut paths);
        let defs = parse_all(&paths)
            .map(|f| extern_defs(&f))
            .unwrap_or_default();
        out.built_ffi.push(BuiltFfi {
            krate: krate.to_string(),
            mod_rs: ffi_dir.join("mod.rs"),
            defs,
        });
    } else if let Some(ffi_dir) = ffi_dir {
        let mod_rs = ffi_dir.join("mod.rs");
        let mut decls = Vec::new();
        let mut extern_sigs = Vec::new();
        // the hand-written Rust of `ffi/`, parsed once: a symbol is defined by an `extern "C" fn`
        // item, never by text
        let mut ffi_paths = Vec::new();
        rs_files(&ffi_dir, &mut ffi_paths);
        let ffi_files = match parse_all(&ffi_paths) {
            Ok(f) => f,
            Err(why) => {
                // Rust that does not parse would not compile in the compiled build either: stop the
                // load, naming the file
                out.problems.push(format!("extern fns of `{krate}`: {why}"));
                return None;
            }
        };
        let defs = extern_defs(&ffi_files);
        out.defined.extend(defs.iter().cloned());
        for d in externs(&programs) {
            // an `extern fn` links by symbol: the package whose `ffi` code defines it serves it,
            // however many packages declare it (an app declares what a sibling's `ffi`
            // defines)
            if !defs.contains(&d.name) {
                continue;
            }
            match crate_fn_sig_in(
                &Opaque {
                    krate,
                    ..Opaque::default()
                },
                d,
            ) {
                Ok(mut sig) => {
                    sig.params.iter_mut().for_each(|(_, p, _)| *p = Pass::Owned);
                    sig.effects = None;
                    sig.call = Some(format!("::{dir_name}::__wj_extern::{}", d.name));
                    sig.ffi = Some(d.name.clone());
                    sig.name = format!("extern::{}", d.name);
                    decls.push(d);
                    extern_sigs.push(sig);
                }
                Err(why) => out.skipped.push(format!("extern {why}")),
            }
        }
        if !decls.is_empty() {
            half.lib_rs.push_str(&format!(
                "#[path = {:?}]\npub mod ffi;\n",
                mod_rs.display().to_string()
            ));
            half.lib_rs.push_str(&extern_shims(&decls, &extern_sigs));
            rs_files(&ffi_dir, &mut half.inputs);
            let ffi = all_modules.iter().enumerate();
            let ffi = ffi.filter(|(_, m)| m.name == "ffi").map(|(i, _)| i);
            half.mounted.extend(ffi);
            sigs.extend(extern_sigs);
        }
    }
    if sigs.is_empty() {
        return None;
    }
    out.sigs.extend(sigs);
    Some(half)
}

/// Is `crate::<module>` of the package in `dir` a Windjammer module?
fn is_wj_module(dir: &Path, module: &str) -> bool {
    let src = dir.join("src");
    let root = if src.is_dir() { &src } else { dir };
    root.join(format!("{module}.wj")).is_file() || root.join(module).join("mod.wj").is_file()
}

/// The crates a library root may name: the ones Rust always has and the dependencies the generated
/// `Cargo.toml` writes.
fn external_crates(written: &BTreeMap<String, bool>) -> BTreeSet<String> {
    ["std", "core", "alloc"]
        .into_iter()
        .map(String::from)
        .chain(written.keys().map(|n| n.replace('-', "_")))
        .collect()
}

/// The Rust halves of the packages of the program rooted at `project_root`. The packages and what
/// each declares come from the project's package graph (what the compiled build uses), never from
/// resolving a dependency on its own. `bridged`: does the host bridge of this run (ADR-0023, `wj
/// run` only) provide the `extern fn` of this name.
pub fn collect(project_root: &Path, bridged: &dyn Fn(&str) -> bool) -> PkgHalves {
    let (mut out, host) = (PkgHalves::default(), HostTarget::default());
    let graph = match crate::package::graph::package_graph(project_root, false) {
        Ok(g) => {
            out.problems
                .extend(crate::package::cargo_edges::problems(project_root, &g));
            g
        }
        Err(e) => {
            // the error `wj check` and `wj build` give: nothing is served from a graph that does
            // not resolve
            out.problems.push(format!(
                "the package graph of {} does not resolve: {e}",
                project_root.display()
            ));
            return out;
        }
    };
    let canon = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let declares = |dir: &Path| -> &[DepNode] {
        if canon(dir) == canon(project_root) {
            return &graph.declares;
        }
        let step = graph.steps.iter().find(|st| st.dir == canon(dir));
        step.map_or(&[], |st| st.declares.as_slice())
    };
    // one crate name is one generated crate: a second package of that name would overwrite the first
    // one's, so the first in the graph (the root package before its dependencies) is served
    let mut named: Vec<(String, PathBuf)> = Vec::new();
    let mut served = Vec::new();
    for (krate, dir) in packages(project_root, &graph) {
        if let Some((_, first)) = named.iter().find(|(k, _)| k == &krate) {
            out.unserved.push(format!("the Rust half of `{}` is not served: another package of the program, {}, is also named `{krate}`; give one of them another name", dir.display(), first.display()));
            continue;
        }
        named.push((krate.clone(), dir.clone()));
        served.push((krate, dir));
    }
    let mut halves: Vec<Half> = served
        .iter()
        .filter_map(|(krate, dir)| package_half(krate, dir, &host, &mut out))
        .collect();
    link::link(&mut halves, &declares, &mut out);
    out.crates = halves
        .into_iter()
        .map(|h| {
            let declares = declares(&h.dir);
            h.into_crate(declares)
        })
        .collect();
    let shared = out
        .crates
        .iter()
        .filter_map(|c| check_dependency_keys(c).err());
    out.problems.extend(shared.collect::<Vec<_>>());
    let warnings = undefined_externs(&out, bridged);
    out.unserved.extend(warnings);
    out.steps = graph.steps;
    out
}

/// A warning for each declared `extern fn` that nothing serves: no mounted `ffi` defines it, the
/// host bridge does not provide it and the C library cannot run it (the same sources as
/// `Interpreter::extern_served`, asked before the program loads). When the reason is an
/// `ffi/mod.rs` that is build output, one warning per such file says so; the others are W0021 each.
/// Never an error: the compiled build may link a symbol the interpreter cannot see, and a
/// declaration nothing calls is harmless. Silent for a program without an `ffi` module, where the
/// load preflight reports the calls.
fn undefined_externs(halves: &PkgHalves, bridged: &dyn Fn(&str) -> bool) -> Vec<String> {
    if !halves.ffi_seen {
        return Vec::new();
    }
    let mut seen = BTreeSet::new();
    let unserved: Vec<&DeclaredExtern> = halves
        .declared
        .iter()
        .filter(|d| {
            let served = halves.defined.contains(&d.name)
                || bridged(&d.name)
                || d.sig.as_ref().is_some_and(ExternSig::in_c_library);
            !served && seen.insert(d.name.as_str())
        })
        .collect();
    let lost_to = |b: &BuiltFfi, d: &DeclaredExtern| b.krate == d.krate || b.defs.contains(&d.name);
    let mut out = Vec::new();
    for b in &halves.built_ffi {
        let n = unserved.iter().filter(|d| lost_to(b, d)).count();
        if n > 0 {
            let lost = format!(
                "{n} `extern fn`(s) of `{}` have no body the interpreter can call [ffi.extern_fn]",
                b.krate
            );
            out.push(build_output_note(
                &b.mod_rs,
                &lost,
                "`ffi/*.rs` without a generated mod.rs",
            ));
        }
    }
    let undefined = unserved
        .iter()
        .filter(|d| !halves.built_ffi.iter().any(|b| lost_to(b, d)));
    out.extend(undefined.map(|d| {
        format!(
            "W0021: extern fn `{0}` is declared in {1} but no package's `ffi` defines it as \
                `extern \"C\" fn {0}`, and the C library cannot serve it; check the spelling (a \
                call to it fails if it runs interpreted)",
            d.name,
            d.file.display()
        )
    }));
    out
}

/// Parse Rust files; the first that does not parse names itself (a decision is never taken from
/// text it could not read).
fn parse_all(paths: &[PathBuf]) -> Result<Vec<syn::File>, String> {
    paths
        .iter()
        .map(|p| {
            let text = std::fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()))?;
            syn::parse_file(&text)
                .map_err(|e| format!("{} does not parse as Rust: {e}", p.display()))
        })
        .collect()
}

/// The C symbols the parsed files define: every `extern "C" fn` item (a foreign declaration inside
/// `extern "C" { .. }` is a use, not a definition).
fn extern_defs(files: &[syn::File]) -> BTreeSet<String> {
    use syn::visit::Visit;
    struct Defs(BTreeSet<String>);
    impl<'ast> Visit<'ast> for Defs {
        fn visit_item_fn(&mut self, f: &'ast syn::ItemFn) {
            let c_abi = f.sig.abi.as_ref().is_some_and(|a| {
                a.name
                    .as_ref()
                    .is_none_or(|n| matches!(n.value().as_str(), "C" | "C-unwind"))
            });
            if c_abi {
                self.0.insert(f.sig.ident.to_string());
            }
            syn::visit::visit_item_fn(self, f);
        }
    }
    let mut d = Defs(BTreeSet::new());
    files.iter().for_each(|f| d.visit_file(f));
    d.0
}

#[cfg(test)]
mod tests;
