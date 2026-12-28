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
use crate::parser::{Expression, Item, Program};
use crate::resolve::{Collected, DefId, DefKind, Found, Ns, ParsedFile, Res, ResolvedProgram};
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

fn parse_text(file: &Path, text: &str) -> Result<Program<'static>, String> {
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
    let graph = edges(&r, programs);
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
            let reached = closure(&graph, &starts).into_iter();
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
) -> HashMap<DefId, BTreeSet<DefId>> {
    let c = &r.collected;
    let mut g: HashMap<DefId, BTreeSet<DefId>> = HashMap::new();
    let mut add = |from: DefId, to: DefId| {
        if from != to {
            g.entry(from).or_default().insert(to);
        }
    };
    // what the resolver decided
    for call in &r.calls {
        let Some(from) = call.enclosing else { continue };
        match &call.res {
            Res::Def(d) => add(from, *d),
            Res::Ambiguous(ds) | Res::MethodCandidates(ds) => ds.iter().for_each(|d| add(from, *d)),
            Res::Local(_) | Res::Prim(_) | Res::Unresolved(_) => {}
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
    let mut uses = |owner: DefId, module: DefId, walk: &mut dyn FnMut(&mut Uses<'_, '_>)| {
        let mut v = Uses {
            c,
            module,
            found: HashSet::new(),
        };
        walk(&mut v);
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
    g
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

    /// A name in value position: a function, constant, unit struct or variant, or `Type::member`.
    fn value(&mut self, name: &str) {
        let segs: Vec<String> = name.split("::").map(str::to_string).collect();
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
        let segs: Vec<String> = path.split("::").map(str::to_string).collect();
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
