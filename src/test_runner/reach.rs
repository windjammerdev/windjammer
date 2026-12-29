//! The reach index: for each test function, the definitions of its package it can reach (functions, methods, types,
//! traits, constants and statics), transitively. `wj test --reaching NAME` runs the tests whose reach holds NAME.
//!
//! The program a test runs in is loaded the way the interpreter loads it (`module_system::sources::test_program_sources`
//! for a package, the script walk for a loose file), parsed once by the crate parser and resolved by `resolve`. A def's
//! edges are what the resolver decided (calls, function values) plus every name its signature, body and attributes
//! mention (`check`'s AST visitor, looked up in the def's module), and the links resolution leaves implicit: a method
//! reaches its impl, an impl its type and trait, a trait method every implementation of it, and a type the methods of
//! its trait impls (operators, `Display`, `Drop` run without a call naming them). The set over-approximates: a local
//! that shadows a global name reaches the global. That errs toward running a test, never toward skipping one.

use super::test_extraction::{TestFunction, TestScope};
use crate::check::semantic::{walk_block, walk_expr, walk_function, walk_item, Visitor};
use crate::module_system::sources::{SourceFile, TestProgram};
use crate::parser::{Expression, Item, Program, Statement};
use crate::resolve::{
    expand_use, Binding, Collected, DefId, DefKind, Found, Ns, ParsedFile, Reason, Res,
    ResolvedProgram, EXTERN_ROOTS,
};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

/// A definition a test reaches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Reached {
    /// Module-qualified path inside the package, without the crate's name (`geometry::Square::area`; a def at the crate
    /// root is just its name).
    pub(crate) path: String,
    pub(crate) name: String,
    /// [`super::def_hash`] of its declaration; `None` for a def that has none of its own (a variant, a bodiless trait
    /// method).
    pub(crate) hash: Option<String>,
}

impl Reached {
    /// `name` is this def's name, its full path, or a `::`-suffix of its path (`Square::area`). A trait impl's method
    /// (`<Square as Shape>::area`) is also named through its type (`Square::area`).
    pub(crate) fn is_named(&self, name: &str) -> bool {
        let suffix =
            |path: &str| path == name || path.strip_suffix(name).is_some_and(|p| p.ends_with("::"));
        self.name == name
            || suffix(&self.path)
            || self.path.contains(" as ") && suffix(&through_type(&self.path))
    }
}

/// `a::<T as Tr>::m` as `a::T::m`. Brackets match by depth, so a generic trait (`<V as Add<V>>::add`) or a generic
/// type (`<Pair<T> as Tr>::m`) keeps its whole qualified segment; a bracket that holds no ` as ` stays as written.
fn through_type(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    let mut rest = path;
    while let Some(open) = rest.find('<') {
        out.push_str(&rest[..open]);
        let inner = &rest[open + 1..];
        let Some(close) = matching_close(inner) else {
            out.push_str(&rest[open..]);
            return out;
        };
        let segment = &inner[..close];
        match top_level_as(segment) {
            Some(at) => out.push_str(&segment[..at]),
            None => {
                out.push('<');
                out.push_str(segment);
                out.push('>');
            }
        }
        rest = &inner[close + 1..];
    }
    out.push_str(rest);
    out
}

/// The index in `s` of the `>` that closes a `<` just before `s`.
fn matching_close(s: &str) -> Option<usize> {
    let mut depth = 0usize;
    for (i, c) in s.char_indices() {
        match c {
            '<' => depth += 1,
            '>' if depth == 0 => return Some(i),
            '>' => depth -= 1,
            _ => {}
        }
    }
    None
}

/// The index of the first ` as ` in `s` outside any `<..>`.
fn top_level_as(s: &str) -> Option<usize> {
    let mut depth = 0usize;
    for (i, c) in s.char_indices() {
        match c {
            '<' => depth += 1,
            '>' => depth = depth.saturating_sub(1),
            ' ' if depth == 0 && s[i..].starts_with(" as ") => return Some(i),
            _ => {}
        }
    }
    None
}

/// The reach of every test of a set of test files, keyed by file and [`TestFunction::display_name`].
#[derive(Debug, Default)]
pub(crate) struct ReachIndex {
    /// The defs of each loaded program, and the name its package is imported by.
    programs: Vec<(Vec<Reached>, Option<String>)>,
    tests: HashMap<(PathBuf, String), (usize, Vec<u32>)>,
    /// Every file of every loaded program, canonical.
    sources: HashSet<PathBuf>,
}

impl ReachIndex {
    /// Load, parse and resolve the programs `tests` run in (one per package, one per loose file), then close each
    /// test's edges. A file that does not parse is an error: its tests could not run either.
    pub(crate) fn build(tests: &[&TestFunction]) -> Result<Self, String> {
        let mut index = ReachIndex::default();
        for group in group_by_program(tests)? {
            let programs = group
                .sources
                .iter()
                .map(|s| parse(&s.file).map(|p| (s.clone(), p)))
                .collect::<Result<Vec<_>, _>>()?;
            index
                .sources
                .extend(group.sources.iter().map(|s| canon(&s.file)));
            let owned: Vec<(&TestFunction, Vec<String>)> =
                group.tests.iter().map(|(t, m)| (*t, m.clone())).collect();
            let (defs, reach) = reach_in(&programs, group.script, group.own.as_deref(), &owned);
            let at = index.programs.len();
            index.programs.push((defs, group.own.clone()));
            for ((t, _), set) in owned.iter().zip(reach) {
                index.tests.insert(key(t), (at, set));
            }
        }
        Ok(index)
    }

    /// What `test` reaches; `None` when it was not indexed or its definition was not found.
    pub(crate) fn reach(&self, test: &TestFunction) -> Option<impl Iterator<Item = &Reached>> {
        let (at, ids) = self.tests.get(&key(test))?;
        let (defs, _) = &self.programs[*at];
        Some(ids.iter().map(move |i| &defs[*i as usize]))
    }

    /// `file` (canonical) is a file of a program a test runs in.
    pub(crate) fn is_source(&self, file: &Path) -> bool {
        self.sources.contains(file)
    }

    /// Some definition of a loaded program has this [`super::def_hash`].
    pub(crate) fn knows(&self, hash: &str) -> bool {
        let mut defs = self.programs.iter().flat_map(|(defs, _)| defs);
        defs.any(|d| d.hash.as_deref() == Some(hash))
    }

    /// `test` reaches a definition named `name` (see [`Reached::is_named`]); a path may start with `crate::` or the
    /// package's name (`shapes::Square`). A test whose reach is unknown (not indexed, or its definition not found)
    /// counts as reaching everything: selection errs toward running a test.
    pub(crate) fn reaches(&self, test: &TestFunction, name: &str) -> bool {
        let Some(reach) = self.reach(test) else {
            return true;
        };
        let own = self
            .tests
            .get(&key(test))
            .and_then(|(at, _)| self.programs[*at].1.as_deref());
        let in_crate = ["crate"]
            .into_iter()
            .chain(own)
            .find_map(|c| name.strip_prefix(c)?.strip_prefix("::"));
        let mut reach = reach.peekable();
        reach.peek().is_none()
            || reach.any(|d| d.is_named(name) || in_crate.is_some_and(|n| d.is_named(n)))
    }
}

fn key(t: &TestFunction) -> (PathBuf, String) {
    (canon(&t.file), t.display_name())
}

fn canon(p: &Path) -> PathBuf {
    p.canonicalize().unwrap_or_else(|_| p.to_path_buf())
}

/// The files of one program and the tests in it, each with the module path of its file.
struct Group<'t> {
    sources: Vec<SourceFile>,
    script: bool,
    own: Option<String>,
    tests: Vec<(&'t TestFunction, Vec<String>)>,
}

/// One program per package (every test file of it mounted together), one per loose test file.
fn group_by_program<'t>(tests: &[&'t TestFunction]) -> Result<Vec<Group<'t>>, String> {
    let mut groups: Vec<Group<'t>> = Vec::new();
    let mut by_entry: HashMap<PathBuf, usize> = HashMap::new();
    let mut by_file: HashMap<PathBuf, (usize, Vec<String>)> = HashMap::new();
    for t in tests {
        let file = canon(&t.file);
        if let Some((g, module)) = by_file.get(&file) {
            groups[*g].tests.push((*t, module.clone()));
            continue;
        }
        let mounted = crate::module_system::sources::test_program_sources(&file)
            .map_err(|e| format!("cannot read the package of {}: {e}", file.display()))?;
        let (g, module) = match mounted {
            Some(TestProgram {
                sources,
                module_path: module,
                entry,
            }) => {
                let own = entry
                    .parent()
                    .and_then(crate::module_system::project::find_manifest_dir);
                let own = own.and_then(|dir| crate::module_system::project::own_lib_name(&dir));
                let mine = sources.iter().find(|s| s.module_path == module).cloned();
                match (by_entry.get(&entry), mine) {
                    // another test file of this package: mount it beside the first, unless its path is taken
                    (Some(&g), Some(mine))
                        if !groups[g].sources.iter().any(|s| s.module_path == module) =>
                    {
                        groups[g].sources.push(mine);
                        (g, module)
                    }
                    (Some(_), _) | (None, _) => {
                        groups.push(Group {
                            sources,
                            script: false,
                            own,
                            tests: Vec::new(),
                        });
                        by_entry.entry(entry).or_insert(groups.len() - 1);
                        (groups.len() - 1, module)
                    }
                }
            }
            None => {
                // a loose file, or a package's crate root: its tests run it as a script, under the package's name
                let own = crate::module_system::project::find_manifest_dir(&file)
                    .and_then(|dir| crate::module_system::project::own_lib_name(&dir));
                groups.push(Group {
                    sources: script_sources(&file)?,
                    script: true,
                    own,
                    tests: Vec::new(),
                });
                (groups.len() - 1, Vec::new())
            }
        };
        groups[g].tests.push((*t, module.clone()));
        by_file.insert(file, (g, module));
    }
    Ok(groups)
}

/// The files a loose test file loads through `use` / `mod` (the interpreter's script walk).
fn script_sources(entry: &Path) -> Result<Vec<SourceFile>, String> {
    use crate::module_system::{project::script_module_roots, script_modules};
    struct Seen;
    impl script_modules::Walked for (Seen, Program<'static>) {
        fn items(&self) -> &[Item<'_>] {
            &self.1.items
        }
    }
    let start = script_modules::Start {
        module_path: Vec::new(),
        roots: script_module_roots(entry),
    };
    let found = script_modules::walk(entry, &start, script_modules::Reach::Roots, |s| {
        parse(&s.file).map(|p| Some((Seen, p)))
    })?;
    Ok(found.into_iter().map(|(s, _)| s).collect())
}

fn parse(file: &Path) -> Result<Program<'static>, String> {
    let text = std::fs::read_to_string(file)
        .map_err(|e| format!("cannot read {}: {e}", file.display()))?;
    parse_text(file, &text)
}

pub(super) fn parse_text(file: &Path, text: &str) -> Result<Program<'static>, String> {
    let tokens = crate::lexer::Lexer::new(text).tokenize_with_locations();
    let name = file.to_string_lossy().to_string();
    crate::parser::Parser::new_with_source(tokens, name, text.to_string())
        .parse()
        .map_err(|e| format!("{}: {e}", file.display()))
}

/// Resolve one program and return its defs and, per test (in order), the ids it reaches (empty when the test's
/// definition is not found).
fn reach_in(
    programs: &[(SourceFile, Program<'static>)],
    script: bool,
    own: Option<&str>,
    tests: &[(&TestFunction, Vec<String>)],
) -> (Vec<Reached>, Vec<Vec<u32>>) {
    let inputs: Vec<ParsedFile<'_>> = programs
        .iter()
        .map(|(s, p)| ParsedFile::new(s.module_path.clone(), s.file.clone(), p))
        .collect();
    let r = crate::resolve::resolve_program_script(&inputs, &[], own, script);
    let c = &r.collected;
    let (graph, unknown) = edges(&r, programs);
    let mut hashes: HashMap<DefId, String> = c
        .decls
        .iter()
        .map(|(d, decl)| (*d, super::def_hash::fn_hash(decl)))
        .collect();
    for (source, program) in programs {
        if let Some(m) = c.module_at(&source.module_path) {
            each_item_def(c, m, &program.items, &mut |def, _, item| {
                hashes.insert(def, super::def_hash::item_hash(item));
            });
        }
    }
    let defs = c
        .defs
        .iter()
        .map(|d| Reached {
            path: d.path.clone(),
            name: d.name.clone(),
            hash: hashes.remove(&d.id),
        })
        .collect();
    let reach = tests
        .iter()
        .map(|(t, module)| {
            let starts = test_defs(c, t, module);
            let reached = closure(&graph, &starts);
            // a def of the closure imports through a glob that did not resolve: the reach is unknown (empty), and an
            // unknown reach counts as reaching everything
            if reached.iter().any(|d| unknown.contains(d)) {
                return Vec::new();
            }
            let reached = reached.into_iter();
            // modules and impl blocks carry edges; a test reaches what they hold, not them
            reached
                .filter(|d| !matches!(c.defs.get(*d).kind, DefKind::Module | DefKind::Impl))
                .map(|d| d.0)
                .collect()
        })
        .collect();
    (defs, reach)
}

/// The defs `test` is, inside the file mounted at `module`.
fn test_defs(c: &Collected<'_>, test: &TestFunction, module: &[String]) -> Vec<DefId> {
    let Some(mut m) = c.module_at(module) else {
        return Vec::new();
    };
    match &test.scope {
        TestScope::TopLevel => items_named(c, m, &test.name, |k| matches!(k, DefKind::Fn)),
        TestScope::InlineMod(mods) => {
            for name in mods {
                match c.child_module_named(m, name) {
                    Some(child) => m = child,
                    None => return Vec::new(),
                }
            }
            items_named(c, m, &test.name, |k| matches!(k, DefKind::Fn))
        }
        TestScope::Assoc(ty) => {
            let types = items_named(c, m, ty, |k| matches!(k, DefKind::Struct | DefKind::Enum));
            types
                .iter()
                .flat_map(|t| c.impls_of.get(t).into_iter().flatten())
                .flat_map(|&i| &c.impls[i].fns)
                .copied()
                .filter(|f| c.defs.get(*f).name == test.name)
                .collect()
        }
    }
}

fn items_named(
    c: &Collected<'_>,
    module: DefId,
    name: &str,
    kind: impl Fn(&DefKind) -> bool,
) -> Vec<DefId> {
    let ids = c.modules.get(&module).and_then(|s| s.items.get(name));
    ids.into_iter()
        .flatten()
        .copied()
        .filter(|d| kind(&c.defs.get(*d).kind))
        .collect()
}

/// Every def reachable from `starts` (included).
fn closure(graph: &HashMap<DefId, BTreeSet<DefId>>, starts: &[DefId]) -> BTreeSet<DefId> {
    let mut seen: BTreeSet<DefId> = starts.iter().copied().collect();
    let mut todo: Vec<DefId> = starts.to_vec();
    while let Some(d) = todo.pop() {
        for &n in graph.get(&d).into_iter().flatten() {
            if seen.insert(n) {
                todo.push(n);
            }
        }
    }
    seen
}

/// Each def's direct uses (see the module doc).
fn edges(
    r: &ResolvedProgram<'_>,
    programs: &[(SourceFile, Program<'static>)],
) -> (HashMap<DefId, BTreeSet<DefId>>, HashSet<DefId>) {
    let c = &r.collected;
    let mut g: HashMap<DefId, BTreeSet<DefId>> = HashMap::new();
    let mut add = |from: DefId, to: DefId| {
        if from != to {
            g.entry(from).or_default().insert(to);
        }
    };
    // defs whose reach cannot be told; a test whose closure holds one counts as reaching everything
    let mut unknown: HashSet<DefId> = HashSet::new();
    // defs that call a name the resolver did not find, with the name's first segment; unknown unless a body-local
    // glob `use` (which the resolver does not bind) supplies that name and `Uses` below pinned the path through it
    let mut not_found: Vec<(DefId, String)> = Vec::new();
    // what the resolver decided
    for call in &r.calls {
        let Some(from) = call.enclosing else { continue };
        match &call.res {
            Res::Def(d) => add(from, *d),
            Res::Ambiguous(ds) | Res::MethodCandidates(ds) => ds.iter().for_each(|d| add(from, *d)),
            Res::Local(_) | Res::Prim(_) => {}
            // outside the program (std, the runtime, another crate), or a method name no program type declares with
            // that arity: no program def runs
            Res::Unresolved(Reason::External(_) | Reason::NoMethodCandidate(_)) => {}
            // a computed callee is a function value or closure, and the def it came from is reached where it was
            // named (`fn_refs` below) or built
            Res::Unresolved(Reason::Dynamic) => {}
            Res::Unresolved(Reason::NotFound(name)) => {
                let head = name.split("::").next().unwrap_or(name);
                not_found.push((from, head.to_string()))
            }
            // an associated item the type does not declare, or `T::f` on a generic parameter: what runs is decided
            // later, and may be a program def, so the reach is unknown
            Res::Unresolved(Reason::NoAssocItem(_) | Reason::GenericDispatch(_)) => {
                unknown.insert(from);
            }
        }
    }
    for f in &r.fn_refs {
        if let Some(from) = f.enclosing {
            add(from, f.def);
        }
    }
    // links resolution leaves implicit
    let mut impls_of_trait: HashMap<DefId, Vec<usize>> = HashMap::new();
    for (i, info) in c.impls.iter().enumerate() {
        for d in info.self_def.iter().chain(&info.trait_def) {
            add(info.def, *d);
        }
        if let Some(t) = info.trait_def {
            impls_of_trait.entry(t).or_default().push(i);
        }
        // any trait impl, the package's own or std's (`Add`, `Display`, `Drop`): its methods run without a call
        // naming them
        if let (Some(ty), Some(_)) = (info.self_def, &info.trait_name) {
            info.fns.iter().for_each(|f| add(ty, *f));
        }
    }
    for d in c.defs.iter() {
        match &d.kind {
            DefKind::Method { owner } | DefKind::AssocFn { owner } | DefKind::Variant { owner } => {
                add(d.id, *owner)
            }
            DefKind::TraitMethod { owner } => {
                add(d.id, *owner);
                let impls = impls_of_trait.get(owner).into_iter().flatten();
                let same = impls
                    .flat_map(|&i| &c.impls[i].fns)
                    .filter(|f| c.defs.get(**f).name == d.name);
                same.for_each(|f| add(d.id, *f));
            }
            DefKind::TypeAlias => {
                if let Some(t) = c.follow_alias(d.id).filter(|t| *t != d.id) {
                    add(d.id, t);
                }
            }
            _ => {}
        }
    }
    // names written in signatures, bodies and attributes
    let mut pinned: HashMap<DefId, HashSet<String>> = HashMap::new();
    let mut uses = |owner: DefId, module: DefId, walk: &mut dyn FnMut(&mut Uses<'_, '_>)| {
        let mut v = Uses {
            c,
            module,
            found: HashSet::new(),
            imported: HashMap::new(),
            unknown: false,
            globs: Vec::new(),
            paths: Vec::new(),
            pinned: HashSet::new(),
        };
        walk(&mut v);
        v.through_globs();
        if v.unknown {
            unknown.insert(owner);
        }
        if !v.pinned.is_empty() {
            pinned.entry(owner).or_default().extend(v.pinned);
        }
        for d in v.found {
            add(owner, d);
        }
    };
    for (&owner, decl) in &c.decls {
        let def = c.defs.get(owner);
        uses(owner, def.module, &mut |v| {
            walk_function(v, decl, &def.location)
        });
    }
    for body in &c.bodies {
        let Some(owner) = body.owner.filter(|o| !c.decls.contains_key(o)) else {
            continue;
        };
        uses(owner, body.module, &mut |v| match body.code {
            crate::resolve::BodyCode::Stmts(s) => walk_block(v, s),
            crate::resolve::BodyCode::Expr(e) => walk_expr(v, e),
        });
    }
    for (source, program) in programs {
        if let Some(m) = c.module_at(&source.module_path) {
            each_item_def(c, m, &program.items, &mut |def, module, item| {
                uses(def, module, &mut |v| walk_item(v, item))
            });
        }
    }
    let through_glob = |d: &DefId, head: &String| pinned.get(d).is_some_and(|p| p.contains(head));
    unknown.extend(
        not_found
            .into_iter()
            .filter(|(d, head)| !through_glob(d, head))
            .map(|(d, _)| d),
    );
    (g, unknown)
}

/// Calls `f(def, module, item)` for each declaration that is not a function (type, trait, alias, constant, static),
/// module by module.
fn each_item_def<'a>(
    c: &Collected<'_>,
    module: DefId,
    items: &'a [Item<'a>],
    f: &mut dyn FnMut(DefId, DefId, &'a Item<'a>),
) {
    for item in items {
        let (name, kind): (&str, fn(&DefKind) -> bool) = match item {
            Item::Mod { name, items, .. } => {
                if let Some(child) = c.child_module_named(module, name) {
                    each_item_def(c, child, items, f);
                }
                continue;
            }
            Item::Struct { decl, .. } => (&decl.name, |k| matches!(k, DefKind::Struct)),
            Item::Enum { decl, .. } => (&decl.name, |k| matches!(k, DefKind::Enum)),
            Item::Trait { decl, .. } => (&decl.name, |k| matches!(k, DefKind::Trait)),
            Item::TypeAlias { name, .. } => (name, |k| matches!(k, DefKind::TypeAlias)),
            Item::Const { name, .. } => (name, |k| matches!(k, DefKind::Const)),
            Item::Static { name, .. } | Item::ExternLet { name, .. } => {
                (name, |k| matches!(k, DefKind::Static))
            }
            // functions and impl methods are walked from their declarations; the rest declares nothing a test reaches
            Item::Function { .. }
            | Item::Impl { .. }
            | Item::Use { .. }
            | Item::Macro { .. }
            | Item::BoundAlias { .. } => continue,
        };
        for owner in items_named(c, module, name, kind) {
            f(owner, module, item);
        }
    }
}

/// Collects the program defs the names it is shown resolve to, in `module`.
struct Uses<'c, 'a> {
    c: &'c Collected<'a>,
    module: DefId,
    found: HashSet<DefId>,
    /// What a `use` inside the body binds: the local name and the path it stands for.
    imported: HashMap<String, Vec<String>>,
    /// A glob `use` inside the body names a module that does not resolve, or a path that may come through a glob
    /// does not resolve to a declaration: what the body reaches is unknown.
    unknown: bool,
    /// The program modules (or enums) a glob `use` inside the body names.
    globs: Vec<DefId>,
    /// Every path the body writes, as written, and whether it is in value position.
    paths: Vec<(String, bool)>,
    /// The first segments of paths a body glob supplies and [`Uses::through_globs`] resolved to declarations.
    pinned: HashSet<String>,
}

impl Uses<'_, '_> {
    fn keep(&mut self, found: Vec<Found>) {
        for f in found {
            if let Found::Def(d) = f {
                self.found.insert(d);
                if let Some(t) = self.c.follow_alias(d) {
                    self.found.insert(t);
                }
            }
        }
    }

    /// `path` as segments, its first one replaced by the path a body-local `use` bound it to.
    fn through_imports(&self, path: &str) -> Vec<String> {
        let mut segs: Vec<String> = path.split("::").map(str::to_string).collect();
        if let Some(target) = self.imported.get(&segs[0]) {
            segs.splice(..1, target.iter().cloned());
        }
        segs
    }

    /// A `use` inside a body, resolved from the def's module (the interpreter's `bind_body_use`): a named, braced or
    /// aliased import reaches what its path resolves to; a glob reaches every item of the module it names, and a glob
    /// that names nothing the program has leaves the reach unknown.
    fn body_use(&mut self, path: &[String], alias: &Option<String>) {
        for decl in expand_use(path, alias, false, &None) {
            let target = self.c.resolve_type_path(self.module, &decl.segments);
            match decl.binding {
                Binding::Named(local) => {
                    self.keep(target);
                    self.keep(self.c.lookup_path_value(self.module, &decl.segments));
                    if !local.is_empty() {
                        self.imported.insert(local, decl.segments);
                    }
                }
                Binding::Glob => {
                    if target.is_empty() {
                        self.unknown = true;
                    }
                    for f in target {
                        match f {
                            Found::Def(m) => {
                                self.found.insert(m);
                                self.glob_items(m);
                                self.globs.push(m);
                            }
                            // std's items are not the program's; any other module outside the program is not
                            // known
                            Found::External(p) => {
                                self.unknown |= p.first().map(String::as_str) != Some("std")
                            }
                        }
                    }
                }
            }
        }
    }

    /// Every item `module` (or the enum it is) holds, and what its `pub use`s re-export.
    fn glob_items(&mut self, module: DefId) {
        let c = self.c;
        for d in c.members.get(&module).into_iter().flatten() {
            self.found.insert(*d);
        }
        let Some(scope) = c.modules.get(&module) else {
            return;
        };
        for d in scope.items.values().flatten() {
            self.keep(vec![Found::Def(*d)]);
        }
        for u in scope.uses.iter().filter(|u| u.is_pub) {
            match &u.binding {
                Binding::Named(n) => {
                    self.keep(c.lookup(module, n, Ns::Value));
                    self.keep(c.lookup(module, n, Ns::Type));
                }
                // a glob re-exported through the module: not followed
                Binding::Glob => self.unknown = true,
            }
        }
    }

    /// The resolver does not bind a body-local glob, so every path the body writes is resolved again here, by
    /// declaration, through each module a body glob names (`Thing::make` is `make` of the glob module's `Thing`,
    /// `inner::f` is `f` of its child module `inner`). It fails closed: a path whose first segment a glob supplies but
    /// that does not resolve to a declaration from there, and a lowercase first segment that names nothing in scope
    /// (the resolver takes it for another crate, while a glob may supply it at run time), leave the reach unknown.
    fn through_globs(&mut self) {
        if self.globs.is_empty() {
            return;
        }
        let c = self.c;
        let globs = self.globs.clone();
        for (path, value) in std::mem::take(&mut self.paths) {
            let segs: Vec<String> = path.split("::").map(str::to_string).collect();
            let head = segs[0].as_str();
            if self.imported.contains_key(head)
                || matches!(head, "self" | "crate" | "super" | "Self")
            {
                continue;
            }
            // only a declaration of the program counts: a module's own glob of another crate is not re-exported by it
            let supplies = |g: &DefId| {
                let found = self.glob_member(*g, head);
                found.iter().any(|f| matches!(f, Found::Def(_)))
            };
            let from: Vec<DefId> = globs.iter().copied().filter(supplies).collect();
            if from.is_empty() {
                let crate_like = head.starts_with(|ch: char| ch.is_lowercase());
                let bound = !c.lookup(self.module, head, Ns::Type).is_empty()
                    || c.resolve_type_path(self.module, &segs[..1])
                        .iter()
                        .any(|f| matches!(f, Found::Def(_)));
                if segs.len() > 1 && crate_like && !bound && !EXTERN_ROOTS.contains(&head) {
                    self.unknown = true;
                }
                continue;
            }
            let mut all = true;
            for g in from {
                all &= self.pin(g, &segs, value);
            }
            if all {
                self.pinned.insert(head.to_string());
            } else {
                self.unknown = true;
            }
        }
    }

    /// What the glob target `g` holds under `name`: a module's scope, or the members (variants, associated items) of
    /// anything else a glob names.
    fn glob_member(&self, g: DefId, name: &str) -> Vec<Found> {
        let c = self.c;
        if c.modules.contains_key(&g) {
            let mut found = c.lookup(g, name, Ns::Type);
            found.extend(c.lookup(g, name, Ns::Value));
            return found;
        }
        let members = c.members.get(&g).into_iter().flatten();
        members
            .filter(|d| c.defs.get(**d).name == name)
            .map(|d| Found::Def(*d))
            .collect()
    }

    /// Resolve `segs` from the glob target `g` and keep what it names; `false` when it names no declaration (a longer
    /// path through a target that is not a module included).
    fn pin(&mut self, g: DefId, segs: &[String], value: bool) -> bool {
        let c = self.c;
        let mut found: Vec<Found> = Vec::new();
        if let [one] = segs {
            found = self.glob_member(g, one);
        } else if c.modules.contains_key(&g) {
            if value {
                let strs: Vec<&str> = segs.iter().map(String::as_str).collect();
                match c.resolve_path_in(g, &strs) {
                    Res::Def(d) => found.push(Found::Def(d)),
                    Res::Ambiguous(ds) | Res::MethodCandidates(ds) => {
                        found.extend(ds.into_iter().map(Found::Def))
                    }
                    _ => {}
                }
            }
            found.extend(c.resolve_type_path(g, segs));
        }
        let pinned = found.iter().any(|f| matches!(f, Found::Def(_)));
        self.keep(found);
        pinned
    }

    /// A name in value position: a function, constant, unit struct or variant, or `Type::member`.
    fn value(&mut self, name: &str) {
        self.paths.push((name.to_string(), true));
        let segs = self.through_imports(name);
        if let [one] = segs.as_slice() {
            self.keep(self.c.lookup(self.module, one, Ns::Value));
            self.keep(self.c.lookup(self.module, one, Ns::Type));
            return;
        }
        self.keep(self.c.lookup_path_value(self.module, &segs));
        self.keep(self.c.resolve_type_path(self.module, &segs));
        self.keep(
            self.c
                .resolve_type_path(self.module, &segs[..segs.len() - 1]),
        );
    }

    fn type_name(&mut self, path: &str) {
        self.paths.push((path.to_string(), false));
        let segs = self.through_imports(path);
        self.keep(self.c.resolve_type_path(self.module, &segs));
    }
}

impl Visitor for Uses<'_, '_> {
    fn expr(&mut self, e: &Expression<'_>) {
        match e {
            Expression::Identifier { name, .. } => self.value(name),
            Expression::StructLiteral { name, .. } => self.type_name(name),
            _ => {}
        }
    }

    fn stmt(&mut self, s: &Statement<'_>) {
        if let Statement::Use { path, alias, .. } = s {
            self.body_use(path, alias);
        }
    }

    fn type_path(&mut self, path: &str, _loc: &Option<crate::source_map::Location>) {
        self.type_name(path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The names `test` reaches in a one-file program.
    fn reach_of(source: &str, test: &str) -> Vec<String> {
        let file = PathBuf::from("fixture_test.wj");
        let program = parse_text(&file, source).expect("fixture parses");
        let programs = vec![(
            SourceFile {
                module_path: Vec::new(),
                file: file.clone(),
            },
            program,
        )];
        let t = TestFunction {
            name: test.to_string(),
            file,
            scope: TestScope::TopLevel,
        };
        let (defs, reach) = reach_in(&programs, true, None, &[(&t, Vec::new())]);
        let mut names: Vec<String> = reach[0]
            .iter()
            .map(|i| defs[*i as usize].path.clone())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn direct_call_is_reached() {
        let src = "fn helper() -> int { 1 }\nfn other() -> int { 2 }\n@test\nfn test_it() { assert_eq(helper(), 1) }\n";
        let r = reach_of(src, "test_it");
        assert!(r.contains(&"helper".to_string()), "{r:?}");
        assert!(!r.contains(&"other".to_string()), "{r:?}");
    }

    const GEOMETRY: &str = "mod geometry {\n    pub fn area(w: int, h: int) -> int { w * h }\n    pub fn unused() -> int { 0 }\n}\n";

    /// `geometry::area` is reached, `geometry::unused` is not, by the one test of `GEOMETRY` plus `rest`.
    fn reaches_area_only(rest: &str) {
        let r = reach_of(&format!("{GEOMETRY}{rest}"), "test_local");
        assert!(r.contains(&"geometry::area".to_string()), "{r:?}");
        assert!(!r.contains(&"geometry::unused".to_string()), "{r:?}");
    }

    #[test]
    fn a_body_local_named_use_is_reached() {
        reaches_area_only(
            "@test\nfn test_local() {\n    use geometry::area\n    assert_eq(area(2, 3), 6)\n}\n",
        );
    }

    #[test]
    fn a_body_local_braced_use_is_reached() {
        reaches_area_only(
            "@test\nfn test_local() {\n    use geometry::{area}\n    assert_eq(area(2, 3), 6)\n}\n",
        );
    }

    #[test]
    fn a_body_local_aliased_use_is_reached() {
        reaches_area_only(
            "@test\nfn test_local() {\n    use geometry::area as a\n    assert_eq(a(2, 3), 6)\n}\n",
        );
    }

    #[test]
    fn a_body_local_module_use_is_reached_through_its_alias() {
        reaches_area_only(
            "@test\nfn test_local() {\n    use crate::geometry as g\n    assert_eq(g::area(2, 3), 6)\n}\n",
        );
    }

    #[test]
    fn a_body_local_glob_use_reaches_every_item_of_the_module() {
        let src = format!("{GEOMETRY}@test\nfn test_local() {{\n    use geometry::*\n    assert_eq(area(1, 1), 1)\n}}\n");
        let r = reach_of(&src, "test_local");
        assert!(
            r.contains(&"geometry::area".to_string())
                && r.contains(&"geometry::unused".to_string()),
            "{r:?}"
        );
    }

    #[test]
    fn a_body_local_use_in_a_helper_is_reached_through_the_helper() {
        reaches_area_only(
            "fn helper() -> int {\n    use geometry::area\n    area(2, 3)\n}\n\
             @test\nfn test_local() { assert_eq(helper(), 6) }\n",
        );
    }

    #[test]
    fn a_body_local_glob_of_a_module_the_program_lacks_leaves_the_reach_unknown() {
        let src = "@test\nfn test_local() {\n    use missing::*\n    assert_eq(1, 1)\n}\n@test\nfn test_plain() { assert_eq(1, 1) }\n";
        let local = fixture_test("test_local", TestScope::TopLevel);
        let plain = fixture_test("test_plain", TestScope::TopLevel);
        let index = index_of(src, &[local.clone(), plain.clone()]);
        // unknown: indexed with an empty reach, so it counts as reaching anything; a test without the glob does not
        assert_eq!(index.reach(&local).map(|r| r.count()), Some(0));
        assert!(index.reaches(&local, "anything"));
        assert!(!index.reaches(&plain, "anything"));
    }

    #[test]
    fn an_unresolved_call_leaves_the_reach_unknown() {
        // a name the resolver cannot find, an associated item the type does not declare, and a call through a generic
        // parameter may each run a program def at run time: the reach is unknown, so the test counts as reaching
        // anything. A std call, a method no program type declares, and a plain call stay known.
        let src = "trait Make {\n    fn make() -> int\n}\n\
                   struct Unit { v: int }\n\
                   impl Make for Unit {\n    fn make() -> int { 1 }\n}\n\
                   fn build<T: Make>(x: T) -> int { T::make() }\n\
                   fn known() -> int { 2 }\n\
                   @test\nfn test_missing() { assert_eq(mystery(1), 1) }\n\
                   @test\nfn test_no_assoc() { assert_eq(Unit::nothing(), 1) }\n\
                   @test\nfn test_generic() { assert_eq(build(Unit { v: 1 }), 1) }\n\
                   @test\nfn test_known() {\n    let v = \"ab\"\n    assert_eq(v.len(), 2)\n    assert_eq(known(), 2)\n}\n";
        let names = [
            "test_missing",
            "test_no_assoc",
            "test_generic",
            "test_known",
        ];
        let tests: Vec<TestFunction> = names
            .iter()
            .map(|n| fixture_test(n, TestScope::TopLevel))
            .collect();
        let index = index_of(src, &tests);
        for t in &tests[..3] {
            assert_eq!(index.reach(t).map(|r| r.count()), Some(0), "{}", t.name);
            assert!(index.reaches(t, "anything"), "{}", t.name);
        }
        let known = &tests[3];
        assert!(index.reaches(known, "known"));
        assert!(!index.reaches(known, "anything"));
    }

    /// A type with inherent methods and a child module, for tests that reach them only through a glob `use`.
    const KINDS: &str = "mod kinds {\n    pub struct Thing { v: int }\n    impl Thing {\n        pub fn make() -> int { 1 }\n        pub fn spare() -> int { 3 }\n    }\n    pub mod inner {\n        pub fn f() -> int { 7 }\n        pub fn g() -> int { 8 }\n    }\n}\n";

    #[test]
    fn a_path_through_a_body_local_glob_is_reached_by_declaration_or_left_unknown() {
        // the resolver does not bind a body-local glob: `Thing::make` and `inner::f` resolve through the module the glob
        // names, while a path a glob supplies but that names no declaration (`Thing::nothing`), and a lowercase head
        // nothing in scope binds (`elsewhere::h`, which a glob may supply at run time), leave the reach unknown; so do a
        // lowercase head a glob supplies whose path pins no declaration (`inner::nothing`, the pin-failure branch) and an
        // uppercase head no glob supplies (`Missing::h`)
        let glob = |name: &str, call: &str| {
            format!("@test\nfn {name}() {{\n    use kinds::*\n    assert_eq({call}, 1)\n}}\n")
        };
        let src = [
            KINDS.to_string(),
            glob("test_glob_assoc", "Thing::make()"),
            glob("test_glob_path", "inner::f()"),
            glob("test_glob_missing", "Thing::nothing()"),
            glob("test_glob_crate", "elsewhere::h()"),
            glob("test_glob_inner_missing", "inner::nothing()"),
            glob("test_glob_missing_head", "Missing::h()"),
        ]
        .concat();
        let names = [
            "test_glob_assoc",
            "test_glob_path",
            "test_glob_missing",
            "test_glob_crate",
            "test_glob_inner_missing",
            "test_glob_missing_head",
        ];
        let tests: Vec<TestFunction> = names
            .iter()
            .map(|n| fixture_test(n, TestScope::TopLevel))
            .collect();
        let index = index_of(&src, &tests);
        let (assoc, path) = (&tests[0], &tests[1]);
        // probe A: the inherent method of a type the glob brings in, and not its other method
        assert!(index.reaches(assoc, "Thing::make"), "{index:?}");
        assert!(!index.reaches(assoc, "Thing::spare"), "{index:?}");
        assert!(!index.reaches(assoc, "inner::f"), "{index:?}");
        // probe B: a function of a child module the glob brings in
        assert!(index.reaches(path, "inner::f"), "{index:?}");
        assert!(!index.reaches(path, "inner::g"), "{index:?}");
        assert!(!index.reaches(path, "Thing::make"), "{index:?}");
        for t in &tests[2..] {
            assert_eq!(index.reach(t).map(|r| r.count()), Some(0), "{}", t.name);
            assert!(index.reaches(t, "anything"), "{}", t.name);
        }
    }

    #[test]
    fn a_path_through_a_module_level_glob_is_reached_by_declaration() {
        // the resolver follows a module-level glob itself: neither path falls through to another crate
        let src = format!(
            "{KINDS}use kinds::*\n\
             @test\nfn test_assoc() {{ assert_eq(Thing::make(), 1) }}\n\
             @test\nfn test_path() {{ assert_eq(inner::f(), 7) }}\n"
        );
        let assoc = fixture_test("test_assoc", TestScope::TopLevel);
        let path = fixture_test("test_path", TestScope::TopLevel);
        let index = index_of(&src, &[assoc.clone(), path.clone()]);
        assert!(index.reaches(&assoc, "Thing::make"), "{index:?}");
        assert!(!index.reaches(&assoc, "inner::f"), "{index:?}");
        assert!(index.reaches(&path, "inner::f"), "{index:?}");
        assert!(!index.reaches(&path, "Thing::make"), "{index:?}");
    }

    #[test]
    fn a_body_local_impl_on_a_nested_generic_type_is_named_through_its_type() {
        // a body-local impl is pathed under its test (`test_local::<..>::into`); the bracket nests three deep on the type
        // side and again on the trait side, so only the matching `>` (not the first one) ends the qualified segment
        let path = "test_local::<Pair<Vec<Option<int>>> as Into<Vec<int>>>::into";
        assert_eq!(
            through_type(path),
            "test_local::Pair<Vec<Option<int>>>::into"
        );
        let reached = Reached {
            path: path.into(),
            name: "into".into(),
            hash: None,
        };
        assert!(reached.is_named("Pair<Vec<Option<int>>>::into"));
        assert!(reached.is_named("test_local::Pair<Vec<Option<int>>>::into"));
        assert!(!reached.is_named("Pair<Vec<Option<int>>::into"));
    }

    #[test]
    fn transitive_call_is_reached() {
        let src = "fn leaf() -> int { 1 }\nfn mid() -> int { leaf() + 1 }\nfn unused() -> int { leaf() }\n\
                   @test\nfn test_it() { assert_eq(mid(), 2) }\n";
        let r = reach_of(src, "test_it");
        assert!(
            r.contains(&"mid".to_string()) && r.contains(&"leaf".to_string()),
            "{r:?}"
        );
        assert!(!r.contains(&"unused".to_string()), "{r:?}");
    }

    #[test]
    fn method_through_a_trait_impl_is_reached() {
        let src = "trait Shape {\n    fn area(self) -> int\n}\n\
                   struct Square { side: int }\n\
                   impl Shape for Square {\n    fn area(self) -> int { side_squared(self.side) }\n}\n\
                   fn side_squared(s: int) -> int { s * s }\n\
                   fn total<T: Shape>(s: T) -> int { s.area() }\n\
                   @test\nfn test_it() { assert_eq(total(Square { side: 2 }), 4) }\n";
        let r = reach_of(src, "test_it");
        for want in ["total", "Shape", "Square", "Square::area", "side_squared"] {
            assert!(
                r.iter().any(|p| Reached {
                    path: p.clone(),
                    name: String::new(),
                    hash: None
                }
                .is_named(want)),
                "{want} not in {r:?}"
            );
        }
    }

    #[test]
    fn const_use_is_reached() {
        let src = "const LIMIT: int = BASE * 2\nconst BASE: int = 5\nconst OTHER: int = 9\n\
                   @test\nfn test_it() { assert_eq(LIMIT, 10) }\n";
        let r = reach_of(src, "test_it");
        assert!(
            r.contains(&"LIMIT".to_string()) && r.contains(&"BASE".to_string()),
            "{r:?}"
        );
        assert!(!r.contains(&"OTHER".to_string()), "{r:?}");
    }

    #[test]
    fn a_test_of_unknown_reach_counts_as_reaching() {
        let t = TestFunction {
            name: "test_x".into(),
            file: "nowhere_test.wj".into(),
            scope: TestScope::TopLevel,
        };
        assert!(ReachIndex::default().reaches(&t, "anything"));
    }

    #[test]
    fn a_name_matches_by_name_path_or_path_suffix() {
        let d = Reached {
            path: "shapes::Square::area".into(),
            name: "area".into(),
            hash: None,
        };
        assert!(
            d.is_named("area") && d.is_named("Square::area") && d.is_named("shapes::Square::area")
        );
        assert!(!d.is_named("are") && !d.is_named("quare::area"));
        let m = Reached {
            path: "shapes::<Square as Shape>::area".into(),
            name: "area".into(),
            hash: None,
        };
        assert!(
            m.is_named("Square::area")
                && m.is_named("shapes::Square::area")
                && m.is_named("<Square as Shape>::area")
        );
        assert!(!m.is_named("Circle::area"));
    }

    #[test]
    fn a_generic_trait_impl_method_is_named_through_its_type() {
        let named = |path: &str, want: &str| {
            Reached {
                path: path.into(),
                name: path.rsplit("::").next().unwrap_or(path).into(),
                hash: None,
            }
            .is_named(want)
        };
        assert!(named("<Square as From<int>>::from", "Square::from"));
        assert!(named("geometry::<Vec2 as Add<Vec2>>::add", "Vec2::add"));
        assert!(named(
            "geometry::<Vec2 as Add<Vec2>>::add",
            "geometry::Vec2::add"
        ));
        assert!(named(
            "<Pair<int> as Into<Map<int, int>>>::into",
            "Pair<int>::into"
        ));
        assert!(!named("geometry::<Vec2 as Add<Vec2>>::add", "Vec2>::add"));
        assert!(!named("geometry::<Vec2 as Add<Vec2>>::add", "Point::add"));
    }

    /// An index of one one-file program and the given tests, the way [`ReachIndex::build`] fills it.
    fn index_of(source: &str, tests: &[TestFunction]) -> ReachIndex {
        let file = PathBuf::from("fixture_test.wj");
        let program = parse_text(&file, source).expect("fixture parses");
        let programs = vec![(
            SourceFile {
                module_path: Vec::new(),
                file,
            },
            program,
        )];
        let owned: Vec<(&TestFunction, Vec<String>)> =
            tests.iter().map(|t| (t, Vec::new())).collect();
        let (defs, reach) = reach_in(&programs, true, None, &owned);
        let mut index = ReachIndex::default();
        index.programs.push((defs, None));
        for (t, set) in tests.iter().zip(reach) {
            index.tests.insert(key(t), (0, set));
        }
        index
    }

    fn fixture_test(name: &str, scope: TestScope) -> TestFunction {
        TestFunction {
            name: name.into(),
            file: "fixture_test.wj".into(),
            scope,
        }
    }

    #[test]
    fn a_test_reaches_a_generic_trait_impl_method_by_its_type() {
        let src = "struct V { x: int }\n\
                   impl Add<V> for V {\n    fn add(self, o: V) -> V { V { x: self.x + o.x } }\n}\n\
                   @test\nfn test_sum() { let c = V { x: 1 } + V { x: 2 }\n assert_eq(c.x, 3) }\n\
                   @test\nfn test_plain() { assert_eq(1, 1) }\n";
        let sum = fixture_test("test_sum", TestScope::TopLevel);
        let plain = fixture_test("test_plain", TestScope::TopLevel);
        let index = index_of(src, &[sum.clone(), plain.clone()]);
        assert!(index.reaches(&sum, "V::add"), "{index:?}");
        assert!(!index.reaches(&plain, "V::add"), "{index:?}");
    }

    #[test]
    fn the_index_knows_the_hash_of_each_definition_as_the_parser_gives_it() {
        // `--affected` hashes the definitions of a changed file from its own parse: the index must hold the same hash
        let src = "fn helper() -> int { 1 }\n@test\nfn test_it() { assert_eq(helper(), 1) }\n";
        let index = index_of(src, &[fixture_test("test_it", TestScope::TopLevel)]);
        let program = parse_text(Path::new("elsewhere.wj"), src).expect("parses");
        let Item::Function { decl, .. } = &program.items[0] else {
            panic!("helper is a function")
        };
        assert!(index.knows(&super::super::def_hash::fn_hash(decl)));
        assert!(!index.knows("not-a-hash"));
    }

    #[test]
    fn an_indexed_test_whose_definition_is_not_found_counts_as_reaching() {
        let src = "fn helper() -> int { 1 }\n@test\nfn test_real() { assert_eq(helper(), 1) }\n";
        let real = fixture_test("test_real", TestScope::TopLevel);
        let gone = fixture_test("test_renamed", TestScope::TopLevel);
        let gone_assoc = fixture_test("test_it", TestScope::Assoc("Missing".into()));
        let index = index_of(src, &[real.clone(), gone.clone(), gone_assoc.clone()]);
        for t in [&gone, &gone_assoc] {
            // indexed, with an empty reach: the definition-not-found branch, not the not-indexed one
            assert_eq!(index.reach(t).map(|r| r.count()), Some(0), "{t:?}");
            assert!(index.reaches(t, "anything"), "{t:?}");
        }
        assert!(index.reaches(&real, "helper") && !index.reaches(&real, "anything"));
    }
}
