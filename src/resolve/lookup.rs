//! Scope lookup: items, imports (explicit, aliased, glob, re-exported) and `crate`/`self`/`super`.
//!
//! Lookup is lazy and cycle-guarded; it never consults methods (those live in impls).

use super::collect::{base_type_name, Collected};
use super::def::{Def, DefId, DefKind};
use super::prelude::{is_always_available, is_prelude_type, is_prelude_value};
use super::uses::Binding;
use crate::stdlib_surface::std_modules::INTERNAL_HEADS;
use std::collections::HashSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Ns {
    Type,
    Value,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Found {
    Def(DefId),
    /// Resolves outside the program; full path attached.
    External(Vec<String>),
}

/// The lookups in progress (a cycle of imports ends there) and the lookup mode, which travels with them: with
/// `explicit_only` the implicit child re-export rule (ADR-0040) is skipped all the way down. A mode in the argument,
/// not in `Collected`, keeps the resolved program immutable and `Sync`, so the interpreter can share it.
#[derive(Default)]
pub(crate) struct Guard {
    seen: Vec<(DefId, String, Ns)>,
    explicit_only: bool,
    /// While set, a lookup does not take a name from a glob of a module outside the program (`use std::test::*`): the
    /// module position of a path written from `crate`/`self`/`super` names the program's own modules, which an outside
    /// glob can never bring in. Also a mode of the lookup, so it travels in the guard (not in `Collected`).
    skip_outside_globs: bool,
    /// The `use` declarations whose own path is being resolved, by module and position in its scope. A `use` never
    /// takes the head of its path from the name it binds itself: `use log::log` names the outside `log::log`, never
    /// `log::log::log`, and `use C::C` next to `enum C { C(int) }` names the variant through the enum.
    resolving: Vec<(DefId, usize)>,
}

impl Guard {
    /// A guard for a lookup that skips the implicit child re-export rule (`reexports.rs`).
    pub(super) fn explicit_only() -> Self {
        Guard {
            seen: Vec::new(),
            explicit_only: true,
            skip_outside_globs: false,
            resolving: Vec::new(),
        }
    }
}

const MAX_ALIAS_DEPTH: u8 = 8;

/// The crate roots of the extern prelude: in scope everywhere, and members of no external module.
pub(super) const EXTERN_ROOTS: &[&str] = &["std", "core", "alloc"];

/// A glob of an external crate (`use krate::module::*`, `glob` its path) never supplies the head of an extern crate
/// path: not a crate the program declares (`crates`, [`Collected::declared_crates`]: `std`, `core`, `alloc`, every
/// dependency and the program's own library name), and not the glob's own head (`krate`, declared or not).
/// `use std::*` binds `fs`, never `std` itself, and `use a::m::*` makes neither `a` nor `b` a member of `m` (a
/// same-named item there is E0659 in Rust). Decided by declaration, never by what the crate holds: the one rule for
/// `lookup_globs` and `Meanings`.
pub(super) fn glob_withholds(glob: &[String], name: &str, crates: &HashSet<String>) -> bool {
    crates.contains(name) || glob.first().map(String::as_str) == Some(name)
}

pub(super) fn accepts(def: &Def, ns: Ns) -> bool {
    match ns {
        Ns::Type => def.in_type_ns(),
        Ns::Value => def.in_value_ns(),
    }
}

fn dedupe(v: Vec<Found>) -> Vec<Found> {
    let mut out: Vec<Found> = Vec::with_capacity(v.len());
    for f in v {
        if !out.contains(&f) {
            out.push(f);
        }
    }
    out
}

/// Is this path rooted in std, or in the crate std lowers to?
pub fn names_std(path: &[String]) -> bool {
    path.first()
        .is_some_and(|head| INTERNAL_HEADS.contains(&head.as_str()))
}

impl<'a> Collected<'a> {
    /// Look `name` up in `module`'s scope (items, imports, globs). An always-available name is never taken from a child
    /// module without an import: `HashMap` in the crate root is std's, whatever `mod shapes` declares.
    pub fn lookup(&self, module: DefId, name: &str, ns: Ns) -> Vec<Found> {
        let mut guard = match is_always_available(name, ns) {
            true => Guard::explicit_only(),
            false => Guard::default(),
        };
        self.lookup_in_module(module, name, ns, &mut guard)
    }

    /// Does the always-available `name` mean something of the program in `module`: its own declaration, or what an import
    /// brings in under that name (`use crate::shapes::HashMap`, `use dep::shout as println`)? Std's own item is no
    /// replacement, however it is imported.
    pub fn replaces_always_available(&self, module: DefId, name: &str, ns: Ns) -> bool {
        let found = self.lookup(module, name, ns);
        if found.is_empty() {
            return self.imports_unseen(module, name);
        }
        found.iter().any(|found| match found {
            Found::Def(_) => true,
            Found::External(path) => {
                !names_std(path) || path.last().is_some_and(|last| last != name)
            }
        })
    }

    /// Does an import bind `name` to nothing that was given (`use crate::shapes::area` where the file of `mod shapes` was
    /// left out)?
    fn imports_unseen(&self, module: DefId, name: &str) -> bool {
        self.modules[&module].uses.iter().any(|u| {
            u.binding == Binding::Named(name.to_string())
                && [Ns::Type, Ns::Value].into_iter().all(|ns| {
                    self.resolve_use_path(module, &u.segments, ns, &mut Guard::default())
                        .is_empty()
                })
        })
    }

    /// Does `module` import by `*` from something that was not given (a file left out, a dependency)? Any name may come from
    /// there, an always-available one too. Std's modules bring in none but their own (`debug` of `std::log`).
    pub fn has_unseen_glob(&self, module: DefId) -> bool {
        self.modules[&module].uses.iter().any(|u| {
            u.binding == Binding::Glob
                && !names_std(&u.segments)
                && self
                    .resolve_use_path(module, &u.segments, Ns::Type, &mut Guard::default())
                    .iter()
                    .any(|found| match found {
                        Found::External(_) => true,
                        Found::Def(target) => self.is_unseen_file(*target),
                    })
        })
    }

    /// `mod shapes` whose file was not given: nothing is known of what it holds.
    fn is_unseen_file(&self, def: DefId) -> bool {
        self.modules
            .get(&def)
            .is_some_and(|scope| scope.items.is_empty() && scope.uses.is_empty())
    }

    /// Resolve a (possibly qualified) type path as written in `module`.
    pub fn resolve_type_path(&self, module: DefId, segs: &[String]) -> Vec<Found> {
        self.resolve_use_path(module, segs, Ns::Type, &mut Guard::default())
    }

    /// What the `index`th `use` of `module` names: its path in the type namespace, then in the value namespace,
    /// resolved without the binding that `use` makes itself (`use log::log` is the outside `log::log`).
    pub fn resolve_own_use(&self, module: DefId, index: usize) -> Vec<Found> {
        let mut out = self.resolve_own_use_in(module, index, Ns::Type);
        out.extend(self.resolve_own_use_in(module, index, Ns::Value));
        out
    }

    /// [`Self::resolve_own_use`] in one namespace: the head of a glob (`use C::*`) names a type-namespace container.
    pub fn resolve_own_use_in(&self, module: DefId, index: usize, ns: Ns) -> Vec<Found> {
        let Some(u) = self.modules.get(&module).and_then(|s| s.uses.get(index)) else {
            return Vec::new();
        };
        let mut guard = Guard {
            resolving: vec![(module, index)],
            ..Guard::default()
        };
        self.resolve_use_path(module, &u.segments, ns, &mut guard)
    }

    pub fn parent_of(&self, module: DefId) -> Option<DefId> {
        self.modules.get(&module).and_then(|m| m.parent)
    }

    pub(super) fn lookup_in_module(&self, module: DefId, name: &str, ns: Ns, guard: &mut Guard) -> Vec<Found> {
        if let Some(special) = self.special_segment(module, name) {
            return if ns == Ns::Type { special } else { Vec::new() };
        }
        let key = (module, name.to_string(), ns);
        if guard.seen.contains(&key) {
            return Vec::new();
        }
        guard.seen.push(key);
        let mut found = self.lookup_direct(module, name, ns, guard);
        if found.is_empty() {
            found = self.lookup_globs(module, name, ns, guard);
            // a glob of something outside the program (`use std::collections::*`) may or may not hold the name: the
            // answer is only a guess, and a package the program has is the better one
            if ns == Ns::Type && found.iter().any(|f| matches!(f, Found::External(_))) {
                if let Some(root) = self.package_root_named(module, name) {
                    found = vec![Found::Def(root)];
                }
            }
        }
        if found.is_empty() && !guard.explicit_only {
            found = self.lookup_child_reexports(module, name, ns, guard);
        }
        if found.is_empty() && ns == Ns::Type && self.is_own_name(module, name) {
            found = vec![Found::Def(self.root)];
        }
        guard.seen.pop();
        dedupe(found)
    }

    /// The package's own library name (`use app::money::cents` in a test of `app`) names the program root, as the
    /// compiled test crate sees it; a module or import of that name wins, as in Rust.
    fn is_own_name(&self, module: DefId, name: &str) -> bool {
        self.own_name.as_deref() == Some(name) && self.crate_root_of(module) == self.root
    }

    /// The root of the package `name` stands for in `module`: a dependency, or the program itself.
    fn package_root_named(&self, module: DefId, name: &str) -> Option<DefId> {
        if self.is_own_name(module, name) {
            return Some(self.root);
        }
        self.crate_roots.iter().copied().find(|d| *d != self.root && self.defs.get(*d).name == name)
    }

    /// The root `crate::` names from inside `module`: its dependency crate's root, else the program root.
    /// Do the extension methods of `package` (a crate root, [`Self::crate_root_of`]) answer calls in `module`: it is
    /// `module`'s own package, or `module` imports from it (`use pkg::..`, any item or module, any alias)?
    pub fn package_visible_in(&self, module: DefId, package: DefId) -> bool {
        if self.crate_root_of(module) == package {
            return true;
        }
        let name = &self.defs.get(package).name;
        self.modules
            .get(&module)
            .is_some_and(|s| s.uses.iter().any(|u| u.segments.first() == Some(name)))
    }

    /// The crate name of a package root: a dependency's mounted name, or the program's own library name.
    pub fn package_name(&self, package: DefId) -> String {
        if package == self.root {
            return self
                .own_name
                .clone()
                .unwrap_or_else(|| "this package".to_string());
        }
        self.defs.get(package).name.clone()
    }

    pub fn crate_root_of(&self, module: DefId) -> DefId {
        let mut cur = module;
        loop {
            if self.crate_roots.contains(&cur) {
                return cur;
            }
            match self.parent_of(cur) {
                Some(p) if p != cur => cur = p,
                _ => return self.root,
            }
        }
    }

    pub(super) fn special_segment(&self, module: DefId, name: &str) -> Option<Vec<Found>> {
        let target = match name {
            "self" => Some(module),
            "crate" => Some(self.crate_root_of(module)),
            "super" => self.parent_of(module).or((self.script_root && module == self.root).then_some(module)),
            _ => return None,
        };
        Some(target.map(Found::Def).into_iter().collect())
    }

    fn lookup_direct(&self, module: DefId, name: &str, ns: Ns, guard: &mut Guard) -> Vec<Found> {
        let scope = &self.modules[&module];
        let mut out: Vec<Found> = scope
            .items
            .get(name)
            .into_iter()
            .flatten()
            .filter(|d| accepts(self.defs.get(**d), ns))
            .map(|d| Found::Def(*d))
            .collect();
        for (index, u) in scope.uses.iter().enumerate() {
            if u.binding != Binding::Named(name.to_string())
                || guard.resolving.contains(&(module, index))
            {
                continue;
            }
            guard.resolving.push((module, index));
            out.extend(self.resolve_use_path(module, &u.segments, ns, guard));
            guard.resolving.pop();
        }
        out
    }

    /// The lenient rule ADR-0040 retires: a module re-exports the public items of its child modules (`pub mod http`
    /// makes `crate::adapters::serve` the same function as `crate::adapters::http::serve`). The generated Rust module
    /// still declares `pub use self::child::*` for every child, so resolution stays lenient and `reexports.rs`
    /// reports (WJ0194) every use that depends on it; with `explicit_only` set this lookup is skipped.
    pub(super) fn lookup_child_reexports(&self, module: DefId, name: &str, ns: Ns, guard: &mut Guard) -> Vec<Found> {
        let mut out = Vec::new();
        let mut children: Vec<DefId> = self.modules[&module]
            .items
            .values()
            .flatten()
            .copied()
            .filter(|d| {
                let def = self.defs.get(*d);
                def.kind == DefKind::Module && def.is_pub && self.parent_of(*d) == Some(module)
            })
            .collect();
        children.sort();
        for child in children {
            let scope = &self.modules[&child];
            if let Some(defs) = scope.items.get(name) {
                out.extend(
                    defs.iter()
                        .filter(|d| {
                            let def = self.defs.get(**d);
                            def.is_pub && def.kind != DefKind::Module && accepts(def, ns)
                        })
                        .map(|d| Found::Def(*d)),
                );
            }
        }
        let _ = guard;
        out
    }

    fn lookup_globs(&self, module: DefId, name: &str, ns: Ns, guard: &mut Guard) -> Vec<Found> {
        let mut out = Vec::new();
        let mut external_glob: Option<Vec<String>> = None;
        for u in &self.modules[&module].uses {
            if u.binding != Binding::Glob {
                continue;
            }
            for target in self.resolve_use_path(module, &u.segments, Ns::Type, guard) {
                match target {
                    Found::Def(d) => out.extend(self.member(d, name, ns, guard, 0)),
                    // an external crate's glob supplies no crate head: `use std::*` binds `fs`, never `std` itself, and
                    // `use windjammer_runtime::test::*` binds no `windjammer_runtime` (`glob_withholds`)
                    Found::External(p) if !glob_withholds(&p, name, &self.declared_crates) => external_glob = Some(p),
                    Found::External(_) => {}
                }
            }
        }
        // The language prelude is declared (`prelude.rs`) and an unseen crate's exports are not: a glob of one never
        // takes a prelude name (`Vec` after `use windjammer_runtime::test::*` is the prelude's `Vec`).
        let prelude = match ns {
            Ns::Type => is_prelude_type(name),
            Ns::Value => is_prelude_value(name),
        };
        if out.is_empty() && !guard.skip_outside_globs && !prelude {
            if let Some(mut p) = external_glob {
                p.push(name.to_string());
                out.push(Found::External(p));
            }
        }
        out
    }

    /// Resolve `segs` starting from `module`'s scope; the final segment is looked up in `ns`. A path inside this one (a
    /// glob's, an alias target's) is resolved for itself: `skip_outside_globs` is the rule of the path being walked.
    pub(crate) fn resolve_use_path(
        &self,
        module: DefId,
        segs: &[String],
        ns: Ns,
        guard: &mut Guard,
    ) -> Vec<Found> {
        let outer = std::mem::replace(&mut guard.skip_outside_globs, false);
        let found = self.resolve_use_path_from(module, segs, ns, guard);
        guard.skip_outside_globs = outer;
        found
    }

    fn resolve_use_path_from(
        &self,
        module: DefId,
        segs: &[String],
        ns: Ns,
        guard: &mut Guard,
    ) -> Vec<Found> {
        let Some((first, rest)) = segs.split_first() else {
            return Vec::new();
        };
        let first_ns = if rest.is_empty() { ns } else { Ns::Type };
        // The head is being looked up already in a scope that declares an item of that name (the root's `mod c` while
        // the root's own `use c::c` is resolved): the lookup in progress answers with that item, so this path, which
        // starts at its own binding, names nothing more. It is no outside crate `c`: taking it for one made a
        // sibling's `use c::c` resolve to `c::c::c::c`. Without such an item (`use log::log`) the head stays outside.
        let declared_in_progress = |m: DefId, guard: &Guard| {
            guard.seen.contains(&(m, first.clone(), first_ns))
                && self.modules[&m]
                    .items
                    .get(first)
                    .is_some_and(|ds| ds.iter().any(|d| accepts(self.defs.get(*d), first_ns)))
        };
        let mut cycle = declared_in_progress(module, guard);
        let mut cur = self.lookup_in_module(module, first, first_ns, guard);
        if cur.is_empty() && module != self.root {
            cycle |= declared_in_progress(self.root, guard);
            cur = self.lookup_in_module(self.root, first, first_ns, guard);
        }
        if cur.is_empty() {
            if cycle && !rest.is_empty() {
                return Vec::new();
            }
            return vec![Found::External(segs.to_vec())];
        }
        // a path written from `crate`/`self`/`super` names the program's own modules: a glob of a module outside the
        // program (`use windjammer_runtime::test::*`) does not declare one, so it is not asked for a module step
        let from_program = matches!(first.as_str(), "crate" | "self" | "super");
        for (i, seg) in rest.iter().enumerate() {
            let is_last = i + 1 == rest.len();
            let seg_ns = if is_last { ns } else { Ns::Type };
            let was_root = cur.contains(&Found::Def(self.root));
            let skip = std::mem::replace(&mut guard.skip_outside_globs, from_program && !is_last);
            cur = self.step(cur, seg, seg_ns, guard);
            guard.skip_outside_globs = skip;
            if cur.is_empty() && (!is_last || was_root) {
                // A module (file) we were not given: outside the program, not a typo.
                return vec![Found::External(segs[..=i + 1].to_vec())];
            }
        }
        cur
    }

    fn step(&self, cur: Vec<Found>, seg: &str, ns: Ns, guard: &mut Guard) -> Vec<Found> {
        let mut next = Vec::new();
        for f in cur {
            match f {
                Found::Def(d) => next.extend(self.member(d, seg, ns, guard, 0)),
                Found::External(mut p) => {
                    p.push(seg.to_string());
                    next.push(Found::External(p));
                }
            }
        }
        dedupe(next)
    }

    /// Named member of a module (scope lookup), enum (variant) or type alias (target's members).
    pub(crate) fn member(
        &self,
        def: DefId,
        name: &str,
        ns: Ns,
        guard: &mut Guard,
        depth: u8,
    ) -> Vec<Found> {
        let d = self.defs.get(def);
        match d.kind {
            DefKind::Module => self.lookup_in_module(def, name, ns, guard),
            DefKind::Enum if ns == Ns::Value => self.variant_named(def, name),
            DefKind::TypeAlias if depth < MAX_ALIAS_DEPTH => {
                // the target's members; an alias of a type outside the program (`type F = std::fs::File`) has the
                // members of that path (`F::open` is `std::fs::File::open`)
                let Some(target) = d.alias_target.as_ref() else {
                    return Vec::new();
                };
                let segs: Vec<String> = target.split("::").map(str::to_string).collect();
                let mut out = Vec::new();
                for t in self.resolve_use_path(d.module, &segs, Ns::Type, guard) {
                    match t {
                        Found::Def(t) => out.extend(self.member(t, name, ns, guard, depth + 1)),
                        Found::External(mut p) => {
                            p.push(name.to_string());
                            out.push(Found::External(p));
                        }
                    }
                }
                dedupe(out)
            }
            _ => Vec::new(),
        }
    }

    pub(crate) fn variant_named(&self, enum_def: DefId, name: &str) -> Vec<Found> {
        self.members
            .get(&enum_def)
            .into_iter()
            .flatten()
            .filter(|v| self.defs.get(**v).name == name)
            .map(|v| Found::Def(*v))
            .collect()
    }

    fn alias_target_def(&self, alias: DefId) -> Option<DefId> {
        let d = self.defs.get(alias);
        let target = d.alias_target.as_ref()?;
        let segs: Vec<String> = target.split("::").map(str::to_string).collect();
        match self.resolve_type_path(d.module, &segs).as_slice() {
            [Found::Def(t)] => Some(*t),
            _ => None,
        }
    }

    /// Strip type aliases: `type A = B` -> `B`'s def.
    pub fn follow_alias(&self, mut def: DefId) -> Option<DefId> {
        for _ in 0..MAX_ALIAS_DEPTH {
            if self.defs.get(def).kind != DefKind::TypeAlias {
                return Some(def);
            }
            def = self.alias_target_def(def)?;
        }
        None
    }

    /// Phase 2: bind each `impl` to its self type / trait and index impls by type.
    pub fn link_impls(&mut self) {
        let links: Vec<(Option<DefId>, Option<DefId>)> = self
            .impls
            .iter()
            .map(|i| {
                let ty = self
                    .single_def(i.module, &i.type_name)
                    .and_then(|d| self.follow_alias(d));
                let tr = i
                    .trait_name
                    .as_deref()
                    .and_then(|t| self.single_def(i.module, t));
                (ty, tr)
            })
            .collect();
        for (idx, (ty, tr)) in links.into_iter().enumerate() {
            self.impls[idx].self_def = ty;
            self.impls[idx].trait_def = tr.filter(|d| self.defs.get(*d).kind == DefKind::Trait);
            if let Some(t) = ty {
                self.impls_of.entry(t).or_default().push(idx);
            }
        }
    }

    fn single_def(&self, module: DefId, type_name: &str) -> Option<DefId> {
        let segs: Vec<String> = base_type_name(type_name)
            .split("::")
            .map(str::to_string)
            .collect();
        match self.resolve_type_path(module, &segs).as_slice() {
            [Found::Def(d)] => Some(*d),
            _ => None,
        }
    }
}

impl<'a> Collected<'a> {
    /// Add crate names to [`Self::declared_crates`] (`-` spelled `_` already, as the manifest's crate names are).
    pub fn declare_crates<S: Into<String>>(&mut self, names: impl IntoIterator<Item = S>) {
        self.declared_crates.extend(names.into_iter().map(Into::into));
    }

    /// Resolve a qualified path whose last segment is in the value namespace.
    pub fn lookup_path_value(&self, module: DefId, segs: &[String]) -> Vec<Found> {
        self.resolve_use_path(module, segs, Ns::Value, &mut Guard::default())
    }
}

#[cfg(test)]
mod tests {
    use super::Found;
    use crate::lexer::Lexer;
    use crate::parser::Parser;
    use crate::resolve::{resolve_program_script, ParsedFile, ResolvedProgram};

    /// The program of `(module, text)` files, resolved with `extern_crates` declared (not mounted) and `own` its
    /// library name.
    fn program(files: &[(&str, &str)], extern_crates: &[&str], own: Option<&str>) -> ResolvedProgram<'static> {
        let parsed: Vec<ParsedFile<'static>> = files
            .iter()
            .map(|(module, text)| {
                let parser = Box::leak(Box::new(Parser::new(Lexer::new(text).tokenize_with_locations())));
                let program = Box::leak(Box::new(parser.parse().expect("parse")));
                ParsedFile::new(split(module), format!("{module}.wj").into(), program)
            })
            .collect();
        let extern_crates: Vec<String> = extern_crates.iter().map(|c| c.to_string()).collect();
        resolve_program_script(&parsed, &[], &extern_crates, own, false)
    }

    fn split(path: &str) -> Vec<String> {
        path.split("::").filter(|s| !s.is_empty()).map(str::to_string).collect()
    }

    /// What `path`, a value written at the program root, resolves to through `Collected` (`lookup_globs` for its head):
    /// `def <path>` for the program's definitions, the full path for one outside of it.
    fn at(rp: &ResolvedProgram<'_>, path: &str) -> Vec<String> {
        let c = &rp.collected;
        let found = c.lookup_path_value(c.root, &split(path));
        found
            .iter()
            .map(|f| match f {
                Found::Def(d) => format!("def {}", c.defs.get(*d).path),
                Found::External(p) => p.join("::"),
            })
            .collect()
    }

    /// The glob's own head is not supplied by the glob, declared or not: the reported doubled path
    /// `windjammer_runtime::test::windjammer_runtime::test::..`.
    // Must-fail: drop the own-head clause of `glob_withholds` and the head becomes
    // `windjammer_runtime::test::windjammer_runtime`.
    #[test]
    fn an_external_glob_does_not_supply_its_own_head() {
        let rp = program(&[("", "use windjammer_runtime::test::*\n")], &[], None);
        assert_eq!(at(&rp, "windjammer_runtime::test::assert_eq"), ["windjammer_runtime::test::assert_eq"]);
        assert_eq!(at(&rp, "assert_eq"), ["windjammer_runtime::test::assert_eq"]);
    }

    /// Another declared crate is not a member of a crate module's glob: `b::f` under `use a::m::*` is `b::f`.
    // Must-fail: leave the declared set out of `glob_withholds` and this is `a::m::b::f`.
    #[test]
    fn an_external_glob_does_not_supply_another_declared_crate() {
        let rp = program(&[("", "use a::m::*\n")], &["a", "b"], None);
        assert_eq!(at(&rp, "b::f"), ["b::f"]);
        assert_eq!(at(&rp, "g"), ["a::m::g"]);
    }

    /// A Rust-crate dependency the manifest declares (not mounted as sources) beside a runtime glob.
    // Must-fail: leave the interpreter's Rust crates out of `declared_crates` and this is
    // `windjammer_runtime::test::serde_json::from_str`.
    #[test]
    fn a_dependency_head_is_not_supplied_by_a_runtime_glob() {
        let rp = program(&[("", "use windjammer_runtime::test::*\n")], &["serde_json"], None);
        assert_eq!(at(&rp, "serde_json::from_str"), ["serde_json::from_str"]);
        assert_eq!(at(&rp, "serde_json::value::Value"), ["serde_json::value::Value"]);
    }

    /// The package's own library name under an external glob still names the program root.
    // Must-fail: leave `own_name` out of `declared_crates` and this is `helper::m::app::f`.
    #[test]
    fn the_own_library_name_is_not_supplied_by_an_external_glob() {
        let rp = program(&[("", "use helper::m::*\npub fn f() -> int { 1 }\n")], &[], Some("app"));
        assert_eq!(at(&rp, "app::f"), ["def f"]);
    }

    /// The extern prelude's roots are declared crates too: `std::fs::read` under a crate's glob is std's.
    #[test]
    fn std_is_not_supplied_by_an_external_glob() {
        let rp = program(&[("", "use helper::m::*\n")], &[], None);
        assert_eq!(at(&rp, "std::fs::read"), ["std::fs::read"]);
        assert_eq!(at(&rp, "core::mem::swap"), ["core::mem::swap"]);
    }

    /// A glob of a module of the program still supplies its names, a module named like a declared crate included.
    #[test]
    fn a_local_glob_still_resolves_its_names() {
        let own = "pub fn f() -> int { 1 }\npub mod b {\n    pub fn g() -> int { 1 }\n}\n";
        let rp = program(&[("", "mod own\nuse own::*\n"), ("own", own)], &["b"], None);
        assert_eq!(at(&rp, "f"), ["def own::f"]);
        assert_eq!(at(&rp, "b::g"), ["def own::b::g"]);
    }
}
