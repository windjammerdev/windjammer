//! Module loader: resolves `use`/`mod` to files so multi-file projects run unchanged.
//!
//! Resolution mirrors the compiler's flat layout: module `a` is `a.wj` or `a/mod.wj`,
//! looked up next to the importing file, then in the project root (and its `src/`).

use super::engine::*;
use super::error::{semantic, Ctl, ErrorKind, RuntimeError};
use crate::module_system::project;
use crate::parser::Program;
use std::path::{Path, PathBuf};

/// Parse `source`. The returned `Program` owns its arenas (the parser can be dropped).
pub fn parse_source(source: &str, file: &str) -> Result<Program<'static>, String> {
    parse_source_renaming(source, file, &std::collections::HashMap::new())
}

/// [`parse_source`] with identifiers renamed token by token (`renames`: old -> new). Used to give
/// same-name private types of different modules distinct names, since the interpreter keys types by name.
pub fn parse_source_renaming(
    source: &str,
    file: &str,
    renames: &std::collections::HashMap<String, String>,
) -> Result<Program<'static>, String> {
    let mut lex = crate::lexer::Lexer::new(source);
    let mut tokens = lex.tokenize_with_locations();
    if !renames.is_empty() {
        for t in tokens.iter_mut() {
            if let crate::lexer::Token::Ident(n) = &t.token {
                if let Some(new) = renames.get(n) {
                    t.token = crate::lexer::Token::Ident(new.clone());
                }
            }
        }
    }
    let program =
        crate::parser::Parser::new_with_source(tokens, file.to_string(), source.to_string())
            .parse()?;
    // `std::arena` (ADR-0025): same feature gate and escape check as the compiler.
    crate::analyzer::arena_escape::gate(&program)?;
    crate::analyzer::task_structure::gate(&program)?;
    crate::analyzer::for_in_mutation::gate(&program)?;
    super::compiled_facts::note_parsed(file, source, renames);
    // the program every engine runs: a renamed std import is the std item it stands for
    Ok(crate::resolve::by_std_path(program))
}

/// The files of the program whose entry is `entry` (entry first), with their module paths.
pub fn program_files(entry: &Path, share: Option<&super::parse_share::ParseShare>) -> Result<Vec<super::project::LoadedFile>, RuntimeError> {
    let project_root = project::find_manifest_dir(entry);
    if !project::is_crate_root_entry(entry) {
        return super::project::script_sources(entry, share);
    }
    let root = project::source_root_for(entry, project_root.as_deref());
    let files = crate::module_system::sources::program_sources(&root, entry).map_err(|e| {
        RuntimeError::new(
            ErrorKind::Semantic,
            format!("cannot read {}: {}", root.display(), e),
        )
    })?;
    super::project::parse_files(&files, share)
}

/// The program a test file runs in, and the module path of the file inside it.
///
/// A test file of a project (`wj.toml` above it, crate root `lib.wj`/`main.wj` in its source root) runs
/// against the whole project, exactly as `wj run` and the compiled `wj test` see it, so `use crate::a::P`
/// reaches sibling modules. The source root is `<project>/src` when it exists, else the project directory
/// (the same layout `module_system::project` uses). A file outside any project is a script.
pub fn test_program_files(file: &Path, share: Option<&super::parse_share::ParseShare>) -> Result<(Vec<super::project::LoadedFile>, Vec<String>, PathBuf), RuntimeError> {
    let file = file.canonicalize().unwrap_or_else(|_| file.to_path_buf());
    let mounted = crate::module_system::sources::test_program_sources(&file)
        .map_err(|e| RuntimeError::new(ErrorKind::Semantic, format!("cannot read the package of {}: {}", file.display(), e)))?;
    let Some(crate::module_system::sources::TestProgram { sources, module_path, entry }) = mounted else {
        return Ok((program_files(&file, share)?, Vec::new(), file));
    };
    Ok((super::project::parse_files(&sources, share)?, module_path, entry))
}

/// The library name the package of `entry` is imported by (`module_system::project::own_lib_name`).
fn own_crate_of(entry: &Path) -> Option<String> {
    project::find_manifest_dir(entry).and_then(|root| project::own_lib_name(&root))
}

/// A script of a package (an example, a tool: any entry that is not the package's own crate root) names the package
/// by its library name (`use my_pkg::f`), exactly as the package's tests do. The package's library is mounted under
/// that name, like a dependency. The package is the one whose `wj.toml` is nearest above the script, wherever the
/// script lives; a package without a `lib.wj` has no library to name. The library is mounted only when a file of the
/// script imports the package by name, so a script that never names it never parses the package's sources. In the
/// flat layout (no `src/`) the project's `examples/` folder is not part of the library.
fn mount_own_library(
    entry: &Path,
    scripts: &[super::project::LoadedFile],
    externals: &mut Vec<(String, Vec<super::project::LoadedFile>)>,
    own: Option<&str>,
) -> Result<(), RuntimeError> {
    use crate::module_system::{project, sources};
    let Some(name) = own else { return Ok(()) };
    if project::is_crate_root_entry(entry)
        || externals.iter().any(|(n, _)| n == name)
        || !scripts
            .iter()
            .any(|f| imports_crate(&f.program.items, name))
    {
        return Ok(());
    }
    let Some((root, lib)) = sources::package_crate_root(entry)
        .filter(|(_, lib)| lib.file_name().is_some_and(|n| n == "lib.wj"))
    else {
        return Ok(());
    };
    let mut files = sources::program_sources(&root, &lib).map_err(|e| {
        RuntimeError::new(
            ErrorKind::Semantic,
            format!("cannot read {}: {}", root.display(), e),
        )
    })?;
    if project::find_manifest_dir(entry).is_some_and(|p| same_file(&p, &root)) {
        let examples = root.join("examples");
        files.retain(|f| !f.file.starts_with(&examples));
    }
    externals.push((name.to_string(), super::project::parse_files(&files, None)?));
    Ok(())
}

/// Whether any `use` in `items` (nested modules included) starts at the crate named `name`. Each `use` is expanded
/// into one path per name it binds (`resolve::expand_use`, the resolver's own reading), because the parser keeps a
/// brace group in one segment: `use pkg::{a, b}` is `["pkg::{a, b}"]`.
fn imports_crate(items: &[crate::parser::Item<'_>], name: &str) -> bool {
    use crate::parser::Item;
    items.iter().any(|item| match item {
        Item::Use {
            path,
            alias,
            is_pub,
            ..
        } => crate::resolve::expand_use(path, alias, *is_pub, &None)
            .iter()
            .any(|decl| decl.segments.first().is_some_and(|s| s == name)),
        Item::Mod { items, .. } => imports_crate(items, name),
        _ => false,
    })
}

fn same_file(a: &Path, b: &Path) -> bool {
    a.canonicalize()
        .ok()
        .zip(b.canonicalize().ok())
        .is_some_and(|(x, y)| x == y)
}

impl Interpreter {
    /// Load a program the way `wj run` sees it: a `main.wj` (or declared binary) owns its source tree and
    /// every module in it is loaded (like the compiled build); a loose script loads what it `use`s.
    /// Names are bound by the compiler's resolver either way (`project.rs`).
    pub fn load_program_at(&mut self, entry: &Path) -> Result<(), RuntimeError> {
        let files = program_files(entry, None)?;
        let mut deps =
            super::deps::dependency_sources(entry, crate::package::Entry::Run, &files, None)?;
        self.own_crate = own_crate_of(entry);
        mount_own_library(
            entry,
            &files,
            &mut deps.windjammer,
            self.own_crate.as_deref(),
        )?;
        self.load_sources_in(files, deps.windjammer, deps.rust, &deps.packages)
    }

    /// Load the program a test file runs in (see [`test_program_files`]); returns the file's module path.
    pub fn load_test_program(&mut self, file: &Path) -> Result<Vec<String>, RuntimeError> {
        let (files, module_path, entry) = test_program_files(file, self.parse_share.as_deref())?;
        let deps = super::deps::dependency_sources(
            &entry,
            crate::package::Entry::Test,
            &files,
            self.parse_share.as_deref(),
        )?;
        self.own_crate = own_crate_of(&entry);
        self.load_sources_in(files, deps.windjammer, deps.rust, &deps.packages)?;
        Ok(module_path)
    }

    /// The module the first name of a path stands for in `module`, when it is one of the caller's own package: a `mod` or
    /// a `use`, seen through the overlay of a function-body `use`. A dependency's or a std module is `None`.
    fn own_child(&self, module: usize, name: &str) -> Option<usize> {
        let mut at = Some(module);
        while let Some(m) = at {
            let imported = || match self.modules[m].imports.get(name) {
                Some(Import::Module(i) | Import::Both(i, ..)) => Some(*i),
                _ => None,
            };
            if let Some(found) = self.modules[m].children.get(name).copied().or_else(imported) {
                return (self.crate_root_module(found) == self.crate_root_module(module)).then_some(found);
            }
            at = self.modules[m].fallback;
        }
        None
    }

    /// `module` as a path from its package's root: `crate`, `crate::math::vec3`.
    fn own_module_path(&self, module: usize) -> String {
        let base = |mut m: usize| {
            while let Some(f) = self.modules[m].fallback {
                m = f;
            }
            m
        };
        let (root, mut at, mut names) = (self.crate_root_module(module), base(module), Vec::new());
        while at != root {
            names.push(self.modules[at].name.as_str());
            let Some(parent) = self.modules[at].parent else { break };
            at = base(parent);
        }
        names.push("crate");
        names.reverse();
        names.join("::")
    }

    /// The error for a call by a path into the caller's own package that nothing declares, in any spelling: `crate::a::f`,
    /// `app::a::f` in package `app`, `a::f` after `use crate::a`, `self::f`, `super::f`. It is a name that does not exist,
    /// with the code of the compiled build, not a feature the interpreter lacks: WJ0002 for a function a module of the
    /// package doesn't have, WJ0006 for a module or type nobody declares. A file with no `wj.toml` above it is a loose
    /// script, whose `crate::` names no package, and is told so. `None`: the path is not one of these, or it names
    /// hand-written Rust of the package, which exists.
    pub(crate) fn unresolved_own_path(&self, path: &str) -> Option<Ctl> {
        let module = self.scope.module;
        let root = self.crate_root_module(module);
        let own_name = self.crate_name_of(module);
        let (head, item) = path.split_once("::")?;
        let mut rest: Vec<&str> = item.split("::").collect();
        // a module called like its package is that module: `math::f` in package `math`
        let named = self.own_child(module, head);
        let from_root = head == "crate" || (named.is_none() && own_name.as_deref() == Some(head));
        let mut at = match head {
            _ if from_root => root,
            "self" => module,
            "super" => self.modules[module].parent.unwrap_or(root),
            _ => named?,
        };
        let package = project::find_manifest_dir(&self.modules[root].file);
        if from_root && package.is_none() {
            return Some(semantic(format!(
                "`crate::{item}` cannot be resolved (WJ0006): this file is not in a package (no wj.toml in or above its directory), so `crate::` names only this script and the files beside it; add a wj.toml at the package root"
            )));
        }
        while rest.len() > 1 {
            let next = match rest[0] {
                "self" => Some(at),
                "super" => self.modules[at].parent,
                name => self.own_child(at, name),
            };
            let Some(next) = next else { break };
            at = next;
            rest.remove(0);
        }
        let owner = self.own_module_path(at);
        if let [function] = rest[..] {
            return Some(semantic(format!("cannot find function `{function}` in `{owner}` (WJ0002)")));
        }
        if at == root && package.as_ref().is_some_and(|p| crate::package::own_rust::is_rust_module(p, rest[0])) {
            return None;
        }
        let holder = match (package, own_name) {
            (Some(_), Some(n)) => format!("package `{n}`"),
            (Some(_), None) => "this package".to_string(),
            (None, _) => "this script".to_string(),
        };
        Some(semantic(format!("`{owner}::{}` cannot be resolved (WJ0006): {holder} has no item by that path", rest.join("::"))))
    }

    /// `unresolved_own_path` for an imported path. The import of the caller's own package arrives by its name (`app::a::f`),
    /// which is the package even where a module has that name too.
    pub(crate) fn unresolved_own_import(&self, path: &str) -> Option<Ctl> {
        let own_name = self.crate_name_of(self.scope.module);
        let item = own_name.and_then(|own| path.strip_prefix(&own)?.strip_prefix("::"));
        item.map_or_else(|| self.unresolved_own_path(path), |item| self.unresolved_own_path(&format!("crate::{item}")))
    }

    fn module_search_dirs(&self, from: usize) -> Vec<PathBuf> {
        let mut dirs = Vec::new();
        let f = &self.modules[from].file;
        if let Some(d) = f.parent() {
            dirs.push(d.to_path_buf());
        }
        let root = self.modules[0]
            .file
            .parent()
            .map(|p| p.to_path_buf())
            .unwrap_or_default();
        dirs.push(root.clone());
        dirs.push(root.join("src"));
        if let Some(p) = root.parent() {
            dirs.push(p.join("src"));
        }
        dirs.dedup();
        dirs
    }

    fn find_module_file(&self, from: usize, name: &str) -> Option<PathBuf> {
        for d in self.module_search_dirs(from) {
            let a = d.join(format!("{}.wj", name));
            if a.is_file() {
                return Some(a);
            }
            let b = d.join(name).join("mod.wj");
            if b.is_file() {
                return Some(b);
            }
        }
        None
    }

    /// Load (or fetch the cached) child module `name` of `from`.
    pub(crate) fn load_child_module(
        &mut self,
        from: usize,
        name: &str,
    ) -> Result<Option<usize>, RuntimeError> {
        if let Some(&m) = self.modules[from].children.get(name) {
            return Ok(Some(m));
        }
        if self.project_loading || self.missing_modules.contains(&(from, name.to_string())) {
            // whole-program loads know every file up front (module_system::sources)
            return Ok(None);
        }
        let Some(file) = self.find_module_file(from, name) else {
            self.missing_modules.insert((from, name.to_string()));
            return Ok(None);
        };
        let canon = file.canonicalize().unwrap_or(file.clone());
        for (i, m) in self.modules.iter().enumerate() {
            if m.file.canonicalize().unwrap_or(m.file.clone()) == canon && i != 0 {
                return Ok(Some(i));
            }
        }
        let src = std::fs::read_to_string(&file).map_err(|e| {
            RuntimeError::new(
                ErrorKind::Semantic,
                format!("cannot read {}: {}", file.display(), e),
            )
        })?;
        let program = parse_source(&src, &file.to_string_lossy()).map_err(|e| {
            RuntimeError::new(
                ErrorKind::Semantic,
                format!("parse error in {}: {}", file.display(), e),
            )
        })?;
        let prog = self.retain_program(program);
        let id = self.new_module(name, file, Some(from));
        self.modules[from].children.insert(name.to_string(), id);
        self.programs.insert(id, prog);
        self.register_items(id, &prog.items)?;
        Ok(Some(id))
    }

    /// Resolve one `use` declaration into the module's import table.
    pub(crate) fn register_use(
        &mut self,
        module: usize,
        path: &[String],
        alias: Option<&str>,
    ) -> Result<(), RuntimeError> {
        if self.project_loading {
            // bound later, all at once, by the shared resolver (project.rs)
            return Ok(());
        }
        // Braced imports arrive as one segment "a::b::{X, Y}".
        if path.len() == 1 && path[0].contains("::{") {
            let (prefix, rest) = path[0].split_once("::{").unwrap();
            let names: Vec<&str> = rest
                .trim_end_matches('}')
                .split(',')
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .collect();
            let base: Vec<String> = prefix.split("::").map(|s| s.to_string()).collect();
            for n in names {
                let mut p = base.clone();
                p.push(n.to_string());
                self.register_use(module, &p, None)?;
            }
            return Ok(());
        }
        if path.is_empty() {
            return Ok(());
        }
        let mut segs: Vec<String> = path
            .iter()
            .map(|s| s.trim_start_matches("./").to_string())
            .collect();
        if segs[0] == "std" || segs[0] == "core" || segs[0] == "alloc" {
            let local = alias
                .map(|s| s.to_string())
                .unwrap_or_else(|| segs.last().unwrap().clone());
            if local != "*" {
                self.modules[module]
                    .imports
                    .insert(local, Import::Std(segs.join("::")));
            } else {
                segs.pop();
                self.modules[module].std_globs.push(segs.join("::"));
            }
            return Ok(());
        }
        // a Rust crate the crate host serves (ADR-0031) is external, as the shared resolver binds it in projects
        if self.serves_crate(&segs[0]) {
            if segs.last().is_some_and(|s| s == "*") {
                segs.pop();
                self.modules[module].std_globs.push(segs.join("::"));
                return Ok(());
            }
            let local = alias.map(|s| s.to_string()).unwrap_or_else(|| segs.last().unwrap().clone());
            self.modules[module].imports.insert(local, Import::Std(segs.join("::")));
            return Ok(());
        }
        // Resolve the first segment to a starting module.
        let mut cur = module;
        let mut start = 0;
        match segs[0].as_str() {
            "crate" => {
                cur = 0;
                start = 1;
            }
            "self" => start = 1,
            "super" => {
                cur = self.modules[module].parent.unwrap_or(0);
                start = 1;
            }
            _ => {}
        }
        let glob = segs.last().map(|s| s == "*").unwrap_or(false);
        if glob {
            segs.pop();
        }
        let mut i = start;
        while i < segs.len() {
            let seg = segs[i].clone();
            let last = i + 1 == segs.len();
            // `use a::name::name`: when the module already defines an item called `name`, the last
            // segment is that item, not the module file `name.wj` found again by the search path.
            let item_shadows_module = last
                && !glob
                && i > start
                && (self.modules[cur].funcs.contains_key(&seg)
                    || self.modules[cur].consts.contains_key(&seg));
            // Is it a module?
            let child = if item_shadows_module {
                None
            } else if cur == 0 && i == start && !self.modules[0].children.contains_key(&seg) {
                self.load_child_module(0, &seg)?
            } else {
                self.load_child_module(cur, &seg)?
            };
            let child = match child {
                Some(c) => Some(c),
                None => match self.modules[cur].imports.get(&seg) {
                    Some(Import::Module(m)) => Some(*m),
                    _ => None,
                },
            };
            if let Some(c) = child {
                if last && !glob {
                    let local = alias.map(|s| s.to_string()).unwrap_or(seg);
                    self.modules[module]
                        .imports
                        .insert(local, Import::Module(c));
                }
                cur = c;
                if last && glob {
                    self.import_glob(module, c);
                }
            } else {
                // an item inside `cur`
                if last {
                    let local = alias.map(|s| s.to_string()).unwrap_or(seg.clone());
                    if i == start && cur == module && local == seg {
                        // `use name` where `name` is neither a module nor an item here: an external crate. An item
                        // import of itself would make every `name::f` resolve back to `name` forever.
                        self.modules[module].imports.insert(local, Import::Std(seg));
                    } else {
                        self.modules[module]
                            .imports
                            .insert(local, Import::Item(cur, seg));
                    }
                } else {
                    // `use Color::Red`: the variant by its declaration, the enum `Color` names in `cur` before this
                    // import binds anything (a path re-read later could reach the import itself: `use C::C`); an
                    // item path only when no registered enum answers (a top-level `use` above its `enum`)
                    let full = segs[i..].join("::");
                    let local = alias
                        .map(|s| s.to_string())
                        .unwrap_or(segs.last().unwrap().clone());
                    let key = self.type_key(cur, &seg).to_string();
                    let variant = match &segs[i + 1..] {
                        [v] => self
                            .enums
                            .get(&key)
                            .and_then(|en| en.variants.iter().position(|d| d.name == v.as_str())),
                        _ => None,
                    };
                    let imp = match variant {
                        Some(idx) => Import::Variant(key, idx),
                        None => Import::Item(cur, full),
                    };
                    self.modules[module].imports.insert(local, imp);
                }
                break;
            }
            i += 1;
        }
        Ok(())
    }

    fn import_glob(&mut self, into: usize, from: usize) {
        let in_body = self.modules[into].fallback.is_some();
        if !self.modules[into].prog_globs.contains(&from) {
            self.modules[into].prog_globs.push(from);
        }
        let names: Vec<String> = self.modules[from].funcs.keys().cloned().collect();
        for n in names {
            if in_body && self.modules[from].funcs[&n].is_pub && !self.imported_in_body(into, &[n.as_str()]) {
                // nearer than the enclosing module's item or import of the name
                self.modules[into].funcs.remove(&n);
                self.modules[into].imports.insert(n.clone(), Import::Item(from, n));
                continue;
            }
            self.modules[into].imports.entry(n.clone()).or_insert(Import::Item(from, n));
        }
        let consts: Vec<String> = self.modules[from].consts.keys().cloned().collect();
        for n in consts {
            self.modules[into]
                .imports
                .entry(n.clone())
                .or_insert(Import::Item(from, n));
        }
        let kids: Vec<(String, usize)> = self.modules[from]
            .children
            .iter()
            .map(|(k, v)| (k.clone(), *v))
            .collect();
        for (n, m) in kids {
            self.modules[into]
                .imports
                .entry(n)
                .or_insert(Import::Module(m));
        }
    }
}

impl Interpreter {
    /// A `use` inside a function body: its block sees the new name. The import lives in a module of its own (one per
    /// statement) that falls back to the enclosing module for everything else.
    pub(crate) fn bind_body_use(
        &mut self,
        stmt: &'static crate::parser::Statement<'static>,
        path: &'static [String],
        alias: Option<&'static str>,
    ) -> Result<(), RuntimeError> {
        let cur = self.scope.module;
        let key = (cur, stmt as *const _ as usize);
        let m = match self.body_use_modules.get(&key) {
            Some(&m) => m,
            None => {
                let (name, file, parent) = {
                    let c = &self.modules[cur];
                    (c.name.clone(), c.file.clone(), c.parent)
                };
                let m = self.new_module(&name, file, parent);
                // a snapshot of what the module binds (statics stay in the module: `fallback`)
                let (funcs, imports, children, globs) = {
                    let c = &self.modules[cur];
                    (
                        c.funcs.clone(),
                        c.imports.clone(),
                        c.children.clone(),
                        c.std_globs.clone(),
                    )
                };
                let o = &mut self.modules[m];
                (o.funcs, o.imports, o.children, o.std_globs) = (funcs, imports, children, globs);
                o.fallback = Some(cur);
                // `self::x` / `super::x` in the path mean the enclosing module's, not this overlay's
                let was_loading = std::mem::replace(&mut self.project_loading, false);
                let r = self.register_use(m, path, alias);
                self.project_loading = was_loading;
                r?;
                self.hide_enclosing_items(m, path, alias);
                self.call_cache.clear();
                self.body_use_modules.insert(key, m);
                m
            }
        };
        self.scope.module = m;
        Ok(())
    }
    /// What a function-body `use` brings in is nearer than an item of the enclosing module with the same name: the copy of
    /// that item leaves the overlay `m`. A glob does not hide what the body imports by name.
    fn hide_enclosing_items(&mut self, m: usize, path: &[String], alias: Option<&str>) {
        let alias = alias.map(str::to_string);
        for u in crate::resolve::expand_use(path, &alias, false, &None) {
            let hidden: Vec<String> = match &u.binding {
                crate::resolve::Binding::Named(name) if self.modules[m].imports.contains_key(name) => vec![name.clone()],
                crate::resolve::Binding::Named(_) => Vec::new(),
                // of a crate or of std; a glob of a program module is `import_glob`'s
                crate::resolve::Binding::Glob => self.modules[m].funcs.keys().filter(|f| !self.glob_functions(m, f).is_empty()).cloned().collect(),
            };
            for name in &hidden {
                self.modules[m].funcs.remove(name);
                self.modules[m].children.remove(name);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::interpreter::value::Value;

    /// One syntax tree registered in two modules that import different functions under one name: a call site belongs to
    /// the module it runs in, whichever of them warmed the call cache.
    #[test]
    fn a_call_site_shared_by_two_modules_keeps_each_modules_import() {
        let defs = "mod a { pub fn f() -> int { 1 } }\nmod b { pub fn f() -> int { 2 } }\nmod x { use crate::a::f }\nmod y { use crate::b::f }\nfn main() {}\n";
        let mut it = Interpreter::new_capturing();
        let defs = it.retain_program(parse_source(defs, "defs.wj").expect("parses"));
        let body =
            it.retain_program(parse_source("fn go() -> int { f() }\n", "body.wj").expect("parses"));
        it.load_program(0, defs).expect("loads");
        let (x, y) = (it.modules[0].children["x"], it.modules[0].children["y"]);
        for m in [x, y] {
            it.register_items(m, &body.items).expect("registers");
        }
        let mut go = |m: usize| {
            let f = it.modules[m].funcs["go"].clone();
            match it.call_func(&f, vec![], None) {
                Ok(Value::Int(n, _)) => n,
                _ => panic!("an integer"),
            }
        };
        assert_eq!([go(x), go(y), go(x), go(y)], [1, 2, 1, 2]);
    }
}
