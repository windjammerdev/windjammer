//! Whole-program loading through the compiler's own module system and resolver.
//!
//! Files come from `module_system::sources` (the compiler's walker and module paths); every `use` is
//! bound by `resolve` (`DefId`s), the same resolver the compiler runs, so a name means the same thing
//! interpreted and compiled. Visibility (`pub`) is checked on the resolved definitions with Rust's rule
//! (a private item is visible in its own module and that module's descendants) and reported with
//! rustc's error code and wording.

use super::engine::*;
use super::error::{ErrorKind, RuntimeError, Span};
use crate::module_system::sources::SourceFile;
use crate::parser::{Item, Program};
use crate::resolve::{Collected, Def, DefId, DefKind, Found, ResolvedProgram};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

/// A parsed program file placed in the module tree.
pub struct LoadedFile {
    pub module_path: Vec<String>,
    pub file: PathBuf,
    pub program: &'static Program<'static>,
}

/// Separately named library roots (dependencies) loaded next to the program: `(crate name, files)`.
/// Each is mounted as a top-level module and treated as its own crate for visibility.
pub type ExternalCrates = Vec<(String, Vec<SourceFile>)>;

pub(super) fn semantic_at(msg: String, loc: Option<&crate::source_map::Location>) -> RuntimeError {
    let mut e = RuntimeError::new(ErrorKind::Semantic, msg);
    e.span = loc.map(|l| Span { file: l.file.to_string_lossy().to_string(), line: l.line, column: l.column });
    e
}

/// Parse every file (parse errors name the file, like the compiler's).
/// With `share`, the parse of a file text seen before in this run is reused (`parse_share.rs`).
pub fn parse_files(files: &[SourceFile], share: Option<&super::parse_share::ParseShare>) -> Result<Vec<LoadedFile>, RuntimeError> {
    let sources: Vec<String> = files
        .iter()
        .map(|f| {
            std::fs::read_to_string(&f.file)
                .map_err(|e| RuntimeError::new(ErrorKind::Semantic, format!("cannot read {}: {}", f.file.display(), e)))
        })
        .collect::<Result<_, _>>()?;
    let parse = |f: &SourceFile, src: &str, renames: &HashMap<String, String>| -> Result<&'static Program<'static>, RuntimeError> {
        let name = f.file.to_string_lossy();
        let parsed = match share {
            Some(s) => s.parse(src, &name, renames),
            None => super::loader::parse_source_renaming(src, &name, renames).map(|p| &*Box::leak(Box::new(p))),
        };
        parsed.map_err(|e| RuntimeError::new(ErrorKind::Semantic, format!("parse error in {}: {}", f.file.display(), e)))
    };
    let mut loaded: Vec<LoadedFile> = Vec::with_capacity(files.len());
    for (f, src) in files.iter().zip(&sources) {
        let program = parse(f, src, &HashMap::new())?;
        loaded.push(LoadedFile { module_path: f.module_path.clone(), file: f.file.clone(), program });
    }
    // Types are keyed by name in the interpreter. Same-name *private* structs of different modules are
    // legal Rust; give each a distinct name inside the files that can see it, then re-parse those files.
    let renames = private_struct_renames(&loaded);
    for (i, r) in renames.iter().enumerate() {
        if !r.is_empty() {
            let program = parse(&files[i], &sources[i], r)?;
            loaded[i].program = program;
        }
    }
    Ok(loaded)
}

/// A name that one module re-exports from std (`pub use std::math::sqrt as root`) is that std item in every module that
/// imports it. `packages` are the module paths the program and its dependencies start at.
fn resolve_reexported_std_names(files: &mut [LoadedFile], packages: &[Vec<String>]) {
    use crate::resolve::{with_std_names_resolved, ModuleFile, StdReexports};
    let package_of = |module: &[String]| {
        packages
            .iter()
            .find(|p| !p.is_empty() && module.starts_with(p))
            .map_or(&[][..], |p| p.as_slice())
    };
    let resolved: Vec<_> = {
        let views = files.iter().map(|f| ModuleFile {
            package: package_of(&f.module_path),
            module: &f.module_path,
            program: f.program,
        });
        let reexports = StdReexports::of(views.clone());
        if reexports.is_empty() {
            return;
        }
        views
            .map(|view| with_std_names_resolved(view, &reexports))
            .collect()
    };
    for (file, resolved) in files.iter_mut().zip(resolved) {
        if let Some(program) = resolved {
            file.program = Box::leak(Box::new(program));
        }
    }
}

/// Per file: renames (`Name` -> `Name__in_<module path>`) for private structs whose name is also defined in
/// another module. A private struct is visible in its own module and that module's descendants.
fn private_struct_renames(files: &[LoadedFile]) -> Vec<HashMap<String, String>> {
    let mut defs: HashMap<&str, Vec<(usize, bool)>> = HashMap::new();
    for (i, f) in files.iter().enumerate() {
        for item in &f.program.items {
            if let Item::Struct { decl, .. } = item {
                defs.entry(decl.name.as_str()).or_default().push((i, decl.is_pub));
            }
        }
    }
    let mut out: Vec<HashMap<String, String>> = vec![HashMap::new(); files.len()];
    for (name, mut places) in defs {
        // outer owners first: a deeper module's own definition overrides an ancestor's rename
        places.sort_by_key(|(i, _)| files[*i].module_path.len());
        let modules: HashSet<&Vec<String>> = places.iter().map(|(i, _)| &files[*i].module_path).collect();
        if modules.len() < 2 {
            continue;
        }
        for (owner, is_pub) in &places {
            if *is_pub {
                continue;
            }
            let base = &files[*owner].module_path;
            let tag = if base.is_empty() { "crate".to_string() } else { base.join("_") };
            let new = format!("{name}__in_{tag}");
            for (j, g) in files.iter().enumerate() {
                if g.module_path.starts_with(base) {
                    out[j].insert(name.to_string(), new.clone());
                }
            }
        }
    }
    out
}

impl crate::module_system::script_modules::Walked for LoadedFile {
    fn items(&self) -> &[Item<'_>] {
        &self.program.items
    }
}

/// Files reachable from a loose script through `use` / `mod` (a script does not own its directory): the walk
/// `wj check` covers a script by (`module_system::script_modules`).
pub fn script_sources(entry: &Path, share: Option<&super::parse_share::ParseShare>) -> Result<Vec<LoadedFile>, RuntimeError> {
    use crate::module_system::{project::script_module_roots, script_modules};
    let start = script_modules::Start { module_path: Vec::new(), roots: script_module_roots(entry) };
    let found = script_modules::walk(entry, &start, script_modules::Reach::Roots, |s| {
        parse_files(std::slice::from_ref(s), share).map(|mut one| one.pop())
    })?;
    // a `use crate::name` that names nothing, with no wj.toml to say where the crate root is, is refused here, not
    // left to fail at the first use of what it names (`wj check` reports the same: `check::project`)
    if let Some(missing) = script_modules::missing_crate_modules_in(entry, &start, &found).first() {
        return Err(RuntimeError::new(ErrorKind::Semantic, format!("{} [WJ0006]\n  help: {}", missing.message(), missing.help())));
    }
    let mut files: Vec<LoadedFile> = found.into_iter().map(|(_, f)| f).collect();
    // a script that reaches its package's crate runs in it: an impl in a module it never names still belongs to the type
    let reached: Vec<SourceFile> = files
        .iter()
        .map(|f| SourceFile {
            module_path: f.module_path.clone(),
            file: f.file.clone(),
        })
        .collect();
    let rest =
        crate::module_system::sources::package_crate_modules(entry, &reached).map_err(|e| {
            RuntimeError::new(
                ErrorKind::Semantic,
                format!("cannot read the package of {}: {}", entry.display(), e),
            )
        })?;
    for s in &rest {
        files.extend(parse_files(std::slice::from_ref(s), share)?);
    }
    Ok(files)
}

impl Interpreter {
    /// Load a program whose files are already known (project mode) and bind it through the resolver.
    /// `rust_crates`: names of Rust-crate dependencies (a call into one that the crate host does not serve is recorded at load and traps at the call).
    pub fn load_sources(
        &mut self,
        files: Vec<LoadedFile>,
        externals: Vec<(String, Vec<LoadedFile>)>,
        rust_crates: Vec<String>,
    ) -> Result<(), RuntimeError> {
        self.load_sources_in(files, externals, rust_crates, &super::deps::Packages::default())
    }

    /// [`Self::load_sources`] for a project whose dependency graph is `packages` (`deps::dependency_sources`): a call
    /// into a module the calling package's own manifest does not declare is refused, naming the dependency chain.
    pub(crate) fn load_sources_in(
        &mut self,
        files: Vec<LoadedFile>,
        externals: Vec<(String, Vec<LoadedFile>)>,
        rust_crates: Vec<String>,
        packages: &super::deps::Packages,
    ) -> Result<(), RuntimeError> {
        let mut all: Vec<LoadedFile> = files;
        let mut crate_paths: Vec<Vec<String>> = Vec::new();
        for (name, lib) in externals {
            if all.iter().any(|f| f.module_path.first() == Some(&name)) {
                return Err(RuntimeError::new(
                    ErrorKind::Semantic,
                    format!("dependency `{}` has the same name as a module of this program", name),
                ));
            }
            self.dep_crates.insert(name.clone());
            crate_paths.push(vec![name.clone()]);
            for mut f in lib {
                f.module_path.insert(0, name.clone());
                all.push(f);
            }
        }
        resolve_reexported_std_names(&mut all, &crate_paths);
        *self.dep_crates = crate_paths
            .iter()
            .filter_map(|p| p.first().cloned())
            .collect();
        let entry = &all[0];
        self.modules[0].file = entry.file.clone();
        self.modules[0].name = entry.file.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        let mut ids: Vec<usize> = Vec::with_capacity(all.len());
        for f in &all {
            ids.push(self.ensure_module_path(&f.module_path, &f.file));
        }
        let decl_files: Vec<(String, &[crate::parser::Item<'_>])> = all.iter().map(|f| (f.module_path.join("::"), &f.program.items[..])).collect();
        self.note_duplicate_types(&decl_files);
        self.project_loading = true;
        for (f, &m) in all.iter().zip(&ids) {
            self.programs.insert(m, f.program);
        }
        let reg: Result<(), RuntimeError> = all.iter().zip(&ids).try_for_each(|(f, &m)| self.register_items(m, &f.program.items));
        self.project_loading = false;
        let impls = std::mem::take(&mut self.deferred_impls);
        reg?;
        let inputs: Vec<crate::resolve::ParsedFile<'static>> = all
            .iter()
            .map(|f| {
                crate::resolve::ParsedFile::new(f.module_path.clone(), f.file.clone(), f.program)
            })
            .collect();
        let dep_names: Vec<String> = crate_paths
            .iter()
            .filter_map(|p| p.first().cloned())
            .collect();
        self.root_crate = self.own_crate.clone();
        let own = self.own_crate.clone().filter(|n| {
            !dep_names.contains(n) && !all.iter().any(|f| f.module_path.first() == Some(n))
        });
        self.own_crate = own.clone();
        let script_root = all[0].module_path.is_empty()
            && !crate::module_system::project::is_crate_root_entry(&all[0].file);
        // the declared crates: mounted dependencies, Rust-crate dependencies and the package's own library name, so
        // that no external glob supplies one of them as a path head (`resolve::Collected::declared_crates`)
        let resolve = || {
            crate::resolve::resolve_program_script(&inputs, &dep_names, &rust_crates, own.as_deref(), script_root)
        };
        // every test of a run loads the same project: one resolve serves them all (`parse_share.rs`)
        let resolved: std::sync::Arc<super::parse_share::Resolved> = match self.parse_share.clone()
        {
            Some(share) => {
                let files = all
                    .iter()
                    .map(|f| {
                        (
                            f.module_path.clone(),
                            f.file.clone(),
                            std::ptr::from_ref(f.program) as usize,
                        )
                    })
                    .collect();
                let key = super::parse_share::ResolveKey {
                    files,
                    dep_names: dep_names.clone(),
                    rust_crates: rust_crates.clone(),
                    own: own.clone(),
                    script_root,
                };
                share.resolved(key, resolve)
            }
            None => std::sync::Arc::new(super::parse_share::Resolved::new(resolve())),
        };
        let module_ids = self.module_ids(&resolved.collected);
        // E0034 decided when the call runs: the receiver's type is the interpreter's to know (`wj check` reports the
        // calls whose receiver type the declarations fix, WJ0214)
        for o in &resolved.open_trait_calls {
            let keys = o.traits.iter().filter_map(|t| {
                let d = resolved.collected.defs.get(*t);
                module_ids.get(&d.module).map(|&m| (self.declared_type_key(m, &d.name), d.path.clone()))
            });
            self.open_trait_calls.insert(o.key.0, keys.collect());
        }
        // a private item used from outside (E0603), or a name its module does not re-export (WJ0194)
        if let Some(refused) = resolved.refusal() {
            return Err(refused);
        }
        self.bind_uses(&resolved, &module_ids)?;
        // impl blocks name their type and trait through the scope just bound (`use a::Show as S; impl S for P`)
        for (m, block) in impls {
            self.register_impl(m, block);
        }
        for (receiver, ty) in resolved.calls.iter().filter_map(|c| c.receiver.as_ref()) {
            let Some(crate::resolve::ReceiverTy::Def(ty)) = ty else {
                continue;
            };
            let d = resolved.collected.defs.get(*ty);
            if let Some(&m) = module_ids.get(&d.module) {
                self.receiver_types
                    .insert(receiver.0, self.declared_type_key(m, &d.name));
            }
        }
        // methods a package adds to another package's type: the rule `wj check` applies (WJ0223, WJ0015), at load
        self.note_extension_imports(&resolved, &module_ids);
        if let Some(x) = resolved.extension_calls.first() {
            let code = if x.kind == crate::resolve::ExtensionCallKind::Ambiguous {
                "WJ0223"
            } else {
                "WJ0015"
            };
            // no span here: `wj check`, which `wj run --interpret` runs first, reports the call's span
            return Err(semantic_at(
                format!("{} ({code}); {}", x.message(), x.help()),
                None,
            ));
        }
        let project_crates: Vec<&str> = [self.own_crate.as_deref(), self.root_crate.as_deref()].into_iter().flatten().collect();
        packages.check_calls(&resolved, &project_crates, &|root| self.builtins.provides_module(root)).map_err(|e| *e)?;
        // an `extern fn` runs when the host bridge provides it or the C library does (scalar signatures)
        let progs: Vec<&crate::parser::Program<'_>> = all.iter().map(|f| f.program).collect();
        let mut deferred = std::mem::take(&mut self.unserved_calls);
        let c_sigs = super::host_bridge::extern_signatures(&progs).unwrap_or_default();
        let bridged = |name: &str| self.extern_served(name, c_sigs.iter().find(|s| s.name == name));
        let std_fn = |path: &str| self.builtins.has_function(path);
        let crate_fn = |path: &str| self.is_crate_fn(path);
        let in_reach = |module: DefId, written: &str| module_ids.get(&module).map(|&m| self.functions_in_reach(m, written)).unwrap_or_default();
        // read only when a glob-reached name is about to be reported (the manifest and its surfaces are not cheap)
        let first_file = all.first().map(|f| f.file.clone());
        let surface = |krate: &str, name: &str| {
            use super::preflight::Surface;
            let root = first_file.as_deref().and_then(|f| f.parent()).and_then(crate::module_system::project::find_manifest_dir);
            let crates = root.map(|r| crate::package::rust_surface::load(&r, crate::package::Entry::Test));
            match crates.as_ref().and_then(|c| c.surfaces.iter().find(|s| s.crate_name == krate)) {
                None => Surface::NoSurface,
                // an invalid surface (WJ0050) may be missing names it meant to declare: no verdict from it
                Some(s) if !s.problems.is_empty() => Surface::NoSurface,
                // `skipped` lists the functions a generated surface could not map: they exist (as `wj check` also counts them)
                Some(s) if s.fns.iter().any(|f| f.name == name) || s.types.iter().any(|t| t == name) || s.skipped.iter().any(|(n, _)| n == name) => Surface::Declared,
                Some(_) => Surface::Absent,
            }
        };
        let checked = super::preflight::check(&all, &resolved, &rust_crates, &crate_fn, &bridged, &std_fn, &in_reach, &surface, &mut deferred);
        self.unserved_calls = deferred;
        checked?;
        self.finish_registration()
    }

    /// Test helper: the module at `path` (created on the way), as a loaded dependency module would be.
    #[cfg(test)]
    pub(crate) fn module_at_for_test(&mut self, path: &[&str]) -> usize {
        let path: Vec<String> = path.iter().map(|s| s.to_string()).collect();
        self.ensure_module_path(&path, Path::new("test.wj"))
    }

    /// Module index for a module path, creating directory/file modules on the way.
    fn ensure_module_path(&mut self, path: &[String], file: &Path) -> usize {
        let mut cur = 0;
        for (i, seg) in path.iter().enumerate() {
            cur = match self.modules[cur].children.get(seg) {
                Some(&c) => c,
                None => {
                    let dir = self.modules[cur].file.parent().map(Path::to_path_buf).unwrap_or_default();
                    let placeholder = if i + 1 == path.len() { file.to_path_buf() } else { dir.join(seg).join("mod.wj") };
                    let c = self.new_module(seg, placeholder, Some(cur));
                    self.modules[cur].children.insert(seg.clone(), c);
                    c
                }
            };
        }
        if !path.is_empty() {
            self.modules[cur].file = file.to_path_buf();
        }
        cur
    }

    /// Interpreter module index of every resolver module def (matched by module path).
    fn module_ids(&self, c: &Collected<'static>) -> HashMap<DefId, usize> {
        let mut by_path: HashMap<String, usize> = HashMap::new();
        let mut stack: Vec<(usize, String)> = vec![(0, String::new())];
        while let Some((m, p)) = stack.pop() {
            for (name, &child) in &self.modules[m].children {
                let cp = if p.is_empty() { name.clone() } else { format!("{}::{}", p, name) };
                stack.push((child, cp));
            }
            by_path.insert(p, m);
        }
        c.defs
            .iter()
            .filter(|d| d.kind == DefKind::Module)
            .filter_map(|d| by_path.get(&d.path).map(|&m| (d.id, m)))
            .collect()
    }

    fn import_for(&self, c: &Collected<'static>, ids: &HashMap<DefId, usize>, d: &Def) -> Option<Import> {
        match d.kind {
            DefKind::Module => ids.get(&d.id).map(|&m| Import::Module(m)),
            DefKind::Variant { owner } => {
                // by declaration: the enum the resolver found, keyed as it was registered in its own module
                let e = c.defs.get(owner);
                let m = *ids.get(&e.module)?;
                let key = self.declared_type_key(m, &e.name);
                let idx = self
                    .enums
                    .get(&key)?
                    .variants
                    .iter()
                    .position(|v| v.name == d.name)?;
                Some(Import::Variant(key, idx))
            }
            _ => ids.get(&d.module).map(|&m| Import::Item(m, d.name.clone())),
        }
    }

    fn bind_uses(&mut self, r: &ResolvedProgram<'static>, ids: &HashMap<DefId, usize>) -> Result<(), RuntimeError> {
        let c = &r.collected;
        let mut scopes: Vec<(&DefId, &crate::resolve::ModuleScope)> = c.modules.iter().collect();
        scopes.sort_by_key(|(d, _)| **d);
        for (mdef, scope) in scopes {
            let Some(&m) = ids.get(mdef) else { continue };
            for (index, u) in scope.uses.iter().enumerate() {
                let segs = &u.segments;
                let found: Vec<Found> = c.resolve_own_use(*mdef, index);
                // a path into a package the program has (its own crate name, a dependency) that dead-ends inside it
                // is not a std/builtin path: an unresolved import here, not a function value later
                if !found.iter().any(|f| matches!(f, Found::Def(_))) && found.iter().any(|f| matches!(f, Found::External(p) if p.len() > 1 && (c.own_name.as_ref() == p.first() || p.first().is_some_and(|n| self.dep_crates.contains(n))))) {
                    return Err(semantic_at(format!("{} ({})", crate::resolve::unresolved_import_message(segs), crate::resolve::UNRESOLVED_IMPORT_CODE), u.location.as_ref()));
                }
                let defs: Vec<&Def> = found.iter().filter_map(|f| match f { Found::Def(d) => Some(c.defs.get(*d)), _ => None }).collect();
                match &u.binding {
                    crate::resolve::Binding::Named(local) => {
                        // a module or type binding wins over a value of the same name (tuple-struct ctor)
                        let pick = defs.iter().find(|d| d.kind == DefKind::Module).or_else(|| defs.first());
                        let value = defs.iter().find(|d| matches!(d.kind, DefKind::Fn | DefKind::Const | DefKind::Static));
                        let imp = match (pick, value) {
                            (Some(m), Some(v)) if m.kind == DefKind::Module => match (self.import_for(c, ids, m), self.import_for(c, ids, v)) {
                                (Some(Import::Module(mi)), Some(Import::Item(im, name))) => Some(Import::Both(mi, im, name)),
                                (a, _) => a,
                            },
                            (Some(d), _) => self.import_for(c, ids, d),
                            (None, _) => None,
                        };
                        let imp = match imp {
                            Some(i) => Some(i),
                            None if pick.is_some() => None,
                            // by the path written: a glob of a crate would claim `std` or a second crate as a name of its own
                            None if self.is_extern_root(&segs[0]) => Some(Import::Std(segs.join("::"))),
                            None => found.iter().find_map(|f| match f {
                                // the resolver names the first module outside the program (`crate::trace_ffi`);
                                // the binding is the whole written path (`crate::trace_ffi::frame_count`)
                                Found::External(p) if p.len() < segs.len() && segs.starts_with(p) => Some(Import::Std(self.external_path(m, segs))),
                                Found::External(p) => Some(Import::Std(self.external_path(m, p))),
                                _ => None,
                            }),
                        };
                        if let Some(imp) = imp {
                            self.modules[m].imports.insert(local.clone(), imp);
                        } else if defs.is_empty() {
                            return Err(semantic_at(format!("{} ({})", crate::resolve::unresolved_import_message(segs), crate::resolve::UNRESOLVED_IMPORT_CODE), u.location.as_ref()));
                        }
                    }
                    crate::resolve::Binding::Glob => {
                        // the last name of the path is missing from a module the program has
                        if found.is_empty() {
                            return Err(semantic_at(format!("{} ({})", crate::resolve::unresolved_import_message(segs), crate::resolve::UNRESOLVED_IMPORT_CODE), u.location.as_ref()));
                        }
                        // `std` or a Rust crate by the path written: the resolver finds `vs` through this glob too, as `vs::vs`
                        let by_path = segs.first().is_some_and(|s| self.is_extern_root(s));
                        if by_path {
                            self.modules[m].std_globs.push(segs.join("::"));
                        }
                        for f in found.iter().filter(|_| !by_path) {
                            if let Found::External(p) = f {
                                if p.first().is_some_and(|s| s == "std" || s == "core" || s == "alloc") {
                                    self.modules[m].std_globs.push(p.join("::"));
                                }
                            }
                        }
                        // the glob as written: the module preflight records a bare call through it under (`only_through_glob`)
                        if found.iter().any(|f| matches!(f, Found::External(p) if !p.first().is_some_and(|s| s == "std" || s == "core" || s == "alloc"))) {
                            self.modules[m].crate_globs.push(u.segments.join("::"));
                        }
                        for d in defs.iter().filter(|d| matches!(d.kind, DefKind::Module | DefKind::Enum)) {
                            self.bind_glob(c, ids, d, m, *mdef);
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// `use target::*`: every name visible in `target` (items and its `pub use`s, globs followed); enum: its variants.
    fn bind_glob(&mut self, c: &Collected<'static>, ids: &HashMap<DefId, usize>, target: &Def, into: usize, from: DefId) {
        let mut names = BTreeSet::new();
        glob_names(c, target, &mut HashSet::new(), &mut names);
        for n in names {
            let segs = [n.clone()];
            let found: Vec<DefId> = if target.kind == DefKind::Enum {
                // an enum is no module scope: its members are its variants (a scope lookup in it has nothing to read)
                c.members
                    .get(&target.id)
                    .into_iter()
                    .flatten()
                    .copied()
                    .filter(|v| c.defs.get(*v).name == n)
                    .collect()
            } else {
                c.lookup(target.id, &segs[0], crate::resolve::Ns::Type)
                    .into_iter()
                    .chain(c.lookup(target.id, &segs[0], crate::resolve::Ns::Value))
                    .filter_map(|f| match f {
                        Found::Def(d) => Some(d),
                        Found::External(_) => None,
                    })
                    .collect()
            };
            let pick = found.iter().map(|d| c.defs.get(*d)).find(|d| c.is_visible_from(d, from) && !matches!(d.kind, DefKind::Impl));
            if let Some(d) = pick {
                match self.import_for(c, ids, d) {
                    // modules that re-export each other hand a module its own item back: that name is already here
                    Some(Import::Item(m, item)) if m == into && item == n => {}
                    Some(imp) => {
                        self.modules[into].imports.entry(n).or_insert(imp);
                    }
                    None => {}
                }
            }
        }
    }
}

/// The names `use target::*` can bring in: an enum's variants; a module's items, its named `pub use`s and, through each
/// `pub use other::*`, the names of `other`. `seen` ends a ring of modules that re-export each other.
fn glob_names(c: &Collected<'static>, target: &Def, seen: &mut HashSet<DefId>, names: &mut BTreeSet<String>) {
    if !seen.insert(target.id) {
        return;
    }
    if target.kind == DefKind::Enum {
        names.extend(c.members.get(&target.id).into_iter().flatten().map(|v| c.defs.get(*v).name.clone()));
        return;
    }
    let Some(scope) = c.modules.get(&target.id) else { return };
    names.extend(scope.items.keys().cloned());
    for u in scope.uses.iter().filter(|u| u.is_pub) {
        match &u.binding {
            crate::resolve::Binding::Named(n) => {
                names.insert(n.clone());
            }
            crate::resolve::Binding::Glob => {
                for f in c.resolve_type_path(target.id, &u.segments) {
                    if let Found::Def(d) = f {
                        glob_names(c, c.defs.get(d), seen, names);
                    }
                }
            }
        }
    }
}
