//! Scope lookup: items, imports (explicit, aliased, glob, re-exported) and `crate`/`self`/`super`.
//!
//! Lookup is lazy and cycle-guarded; it never consults methods (those live in impls).
//!
//! The lookups themselves are methods of [`Lookups`], which keeps their answers for one pass over the program
//! (`lookup_walk.rs`); what needs no lookup is a method of [`Collected`].

use super::collect::{base_type_name, Collected};
use super::def::{Def, DefId, DefKind};
use super::lookup_walk::{same_start, Lookups, Walk};
use super::prelude::{is_always_available, is_prelude_type, is_prelude_value};
use super::uses::Binding;
use crate::stdlib_surface::std_modules::INTERNAL_HEADS;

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

const MAX_ALIAS_DEPTH: u8 = 8;

/// The crate roots of the extern prelude: in scope everywhere, and members of no external module.
pub(super) const EXTERN_ROOTS: &[&str] = &["std", "core", "alloc"];

pub(super) fn accepts(def: &Def, ns: Ns) -> bool {
    match ns {
        Ns::Type => def.in_type_ns(),
        Ns::Value => def.in_value_ns(),
    }
}

/// Each thing found once. A definition of the program wins over a name that may come from outside of it.
pub(super) fn distinct(v: Vec<Found>) -> Vec<Found> {
    let mut out: Vec<Found> = Vec::with_capacity(v.len());
    for f in v {
        if !out.contains(&f) {
            out.push(f);
        }
    }
    if out.iter().any(|f| matches!(f, Found::Def(_))) {
        out.retain(|f| matches!(f, Found::Def(_)));
    }
    out
}

/// Is this path rooted in std, or in the crate std lowers to?
pub fn names_std(path: &[String]) -> bool {
    path.first()
        .is_some_and(|head| INTERNAL_HEADS.contains(&head.as_str()))
}

impl<'a> Lookups<'_, 'a> {
    /// Look `name` up in `module`'s scope (items, imports, globs). An always-available name is never taken from a child
    /// module without an import: `HashMap` in the crate root is std's, whatever `mod shapes` declares.
    pub fn lookup(&self, module: DefId, name: &str, ns: Ns) -> Vec<Found> {
        let mut walk = match is_always_available(name, ns) {
            true => Walk::explicit_only(),
            false => Walk::new(),
        };
        self.lookup_in_module(module, name, ns, &mut walk)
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
                    self.resolve_use_path(module, &u.segments, ns, &mut Walk::new())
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
                    .resolve_use_path(module, &u.segments, Ns::Type, &mut Walk::new())
                    .iter()
                    .any(|found| match found {
                        Found::External(_) => true,
                        Found::Def(target) => self.is_unseen_file(*target),
                    })
        })
    }

    /// Resolve a (possibly qualified) type path as written in `module`.
    pub fn resolve_type_path(&self, module: DefId, segs: &[String]) -> Vec<Found> {
        self.resolve_use_path(module, segs, Ns::Type, &mut Walk::new())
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
        self.resolve_use_path(
            module,
            &u.segments,
            ns,
            &mut Walk::resolving_use(module, index, ns),
        )
    }

    /// Is a `use` of `module` that binds `name` being resolved? Then a lookup of `name` there answers without it, and an
    /// answer kept from elsewhere does not hold.
    pub(super) fn resolves_a_use_of(&self, module: DefId, name: &str, walk: &Walk) -> bool {
        walk.uses_resolving().any(|(m, index)| {
            m == module
                && self.modules[&m]
                    .uses
                    .get(index)
                    .is_some_and(|u| matches!(&u.binding, Binding::Named(n) if n == name))
        })
    }

    /// What `name` means in `module`: its items and imports, else its globs, else (ADR-0040) its children's items.
    pub(super) fn lookup_scope(
        &self,
        module: DefId,
        name: &str,
        ns: Ns,
        walk: &mut Walk,
    ) -> Vec<Found> {
        let mut found = self.lookup_direct(module, name, ns, walk);
        if found.is_empty() {
            found = self.lookup_globs(module, name, ns, walk);
            // a glob of something outside the program (`use std::collections::*`) may or may not hold the name: the
            // answer is only a guess, and a package the program has is the better one
            if ns == Ns::Type && found.iter().any(|f| matches!(f, Found::External(_))) {
                if let Some(root) = self.package_root_named(module, name) {
                    found = vec![Found::Def(root)];
                }
            }
        }
        if found.is_empty() && !walk.explicit_only {
            found = self.lookup_child_reexports(module, name, ns);
        }
        if found.is_empty() && ns == Ns::Type && self.is_own_name(module, name) {
            found = vec![Found::Def(self.root)];
        }
        found
    }
}

impl<'a> Collected<'a> {
    /// `mod shapes` whose file was not given: nothing is known of what it holds.
    fn is_unseen_file(&self, def: DefId) -> bool {
        self.modules
            .get(&def)
            .is_some_and(|scope| scope.items.is_empty() && scope.uses.is_empty())
    }

    pub fn parent_of(&self, module: DefId) -> Option<DefId> {
        self.modules.get(&module).and_then(|m| m.parent)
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
}

impl<'a> Lookups<'_, 'a> {
    fn lookup_direct(&self, module: DefId, name: &str, ns: Ns, walk: &mut Walk) -> Vec<Found> {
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
            if u.binding != Binding::Named(name.to_string()) {
                continue;
            }
            // the answer then depends on the lookup that resolves this `use`
            if walk.skip_use_in_resolution(module, index) {
                continue;
            }
            walk.start_resolving(module, index);
            out.extend(self.resolve_use_path(module, &u.segments, ns, walk));
            walk.stop_resolving();
        }
        out
    }
}

impl<'a> Collected<'a> {
    /// The lenient rule ADR-0040 retires: a module re-exports the public items of its child modules (`pub mod http`
    /// makes `crate::adapters::serve` the same function as `crate::adapters::http::serve`). The generated Rust module
    /// still declares `pub use self::child::*` for every child, so resolution stays lenient and `reexports.rs`
    /// reports (WJ0194) every use that depends on it; with `explicit_only` set this lookup is skipped.
    pub(super) fn lookup_child_reexports(&self, module: DefId, name: &str, ns: Ns) -> Vec<Found> {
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
        out
    }
}

impl<'a> Lookups<'_, 'a> {
    fn lookup_globs(&self, module: DefId, name: &str, ns: Ns, walk: &mut Walk) -> Vec<Found> {
        let mut out = Vec::new();
        let mut external_glob: Option<Vec<String>> = None;
        for u in &self.modules[&module].uses {
            if u.binding != Binding::Glob {
                continue;
            }
            for target in self.resolve_use_path(module, &u.segments, Ns::Type, walk) {
                match target {
                    Found::Def(d) => out.extend(self.member(d, name, ns, walk, 0)),
                    // an external crate does not export the extern prelude's crate roots: `use std::*` binds `fs`, never
                    // `std` itself (else the glob's own head would resolve through it, to `std::std`)
                    // nor its own head: `use windjammer_runtime::test::*` binds no `windjammer_runtime`, so the glob's
                    // path never resolves through itself (to `windjammer_runtime::test::windjammer_runtime`)
                    Found::External(p) if p.first().is_some_and(|h| h == name) => {}
                    Found::External(p) if !EXTERN_ROOTS.contains(&name) => external_glob = Some(p),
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
        if out.is_empty() && !walk.skip_outside_globs && !prelude {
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
        walk: &mut Walk,
    ) -> Vec<Found> {
        let outer = std::mem::replace(&mut walk.skip_outside_globs, false);
        let found = self.resolve_use_path_from(module, segs, ns, walk);
        walk.skip_outside_globs = outer;
        found
    }

    fn resolve_use_path_from(
        &self,
        module: DefId,
        segs: &[String],
        ns: Ns,
        walk: &mut Walk,
    ) -> Vec<Found> {
        let Some((first, rest)) = segs.split_first() else {
            return Vec::new();
        };
        let first_ns = if rest.is_empty() { ns } else { Ns::Type };
        // The head is being looked up already in a scope that declares an item of that name (the root's `mod c` while
        // the root's own `use c::c` is resolved): the lookup in progress answers with that item, so this path, which
        // starts at its own binding, names nothing more. It is no outside crate `c`: taking it for one made a
        // sibling's `use c::c` resolve to `c::c::c::c`. Without such an item (`use log::log`) the head stays outside.
        let declared_in_progress = |m: DefId, walk: &mut Walk| {
            let declared = self.modules[&m]
                .items
                .get(first)
                .is_some_and(|ds| ds.iter().any(|d| accepts(self.defs.get(*d), first_ns)));
            declared
                .then(|| walk.running_at(m, first, first_ns))
                .flatten()
        };
        let mut cycle = declared_in_progress(module, walk);
        let (mut cur, in_cycle) = walk.watch(|w| self.lookup_in_module(module, first, first_ns, w));
        if in_cycle
            && !cur.is_empty()
            && !self.root_gives_the_same(&cur, module, first, first_ns, walk)
        {
            walk.leans_on_itself();
        }
        if cur.is_empty() && module != self.root {
            cycle = cycle.or_else(|| declared_in_progress(self.root, walk));
            let (at_root, in_cycle) =
                walk.watch(|w| self.lookup_in_module(self.root, first, first_ns, w));
            if in_cycle && !at_root.is_empty() {
                walk.leans_on_itself();
            }
            cur = at_root;
        }
        if cur.is_empty() {
            if let Some(at) = cycle.filter(|_| !rest.is_empty()) {
                walk.depend_on(at);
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
            let skip = std::mem::replace(&mut walk.skip_outside_globs, from_program && !is_last);
            let (next, in_cycle) = walk.watch(|w| self.step(cur, seg, seg_ns, w));
            walk.skip_outside_globs = skip;
            cur = next;
            if cur.is_empty() && (!is_last || was_root) {
                if in_cycle {
                    walk.leans_on_itself();
                }
                // A module (file) we were not given: outside the program, not a typo.
                return vec![Found::External(segs[..=i + 1].to_vec())];
            }
        }
        cur
    }

    /// Would a path that starts at `cur` in `module` start at the same thing when `module` itself has no answer yet? It
    /// then starts from the root, and the root must have its answer without the cycle.
    fn root_gives_the_same(
        &self,
        cur: &[Found],
        module: DefId,
        first: &str,
        ns: Ns,
        walk: &mut Walk,
    ) -> bool {
        if module == self.root {
            return false;
        }
        let (at_root, in_cycle) = walk.watch(|w| self.lookup_in_module(self.root, first, ns, w));
        !in_cycle && same_start(cur, &at_root)
    }

    fn step(&self, cur: Vec<Found>, seg: &str, ns: Ns, walk: &mut Walk) -> Vec<Found> {
        let mut next = Vec::new();
        for f in cur {
            match f {
                Found::Def(d) => {
                    let (found, in_cycle) = walk.watch(|w| self.member(d, seg, ns, w, 0));
                    if in_cycle && !found.is_empty() {
                        walk.leans_on_itself();
                    }
                    next.extend(found);
                }
                Found::External(mut p) => {
                    p.push(seg.to_string());
                    next.push(Found::External(p));
                }
            }
        }
        distinct(next)
    }

    /// Named member of a module (scope lookup), enum (variant) or type alias (target's members).
    pub(crate) fn member(
        &self,
        def: DefId,
        name: &str,
        ns: Ns,
        walk: &mut Walk,
        depth: u8,
    ) -> Vec<Found> {
        let d = self.defs.get(def);
        match d.kind {
            DefKind::Module => self.lookup_in_module(def, name, ns, walk),
            DefKind::Enum if ns == Ns::Value => self.variant_named(def, name),
            DefKind::TypeAlias if depth < MAX_ALIAS_DEPTH => {
                // the target's members; an alias of a type outside the program (`type F = std::fs::File`) has the
                // members of that path (`F::open` is `std::fs::File::open`)
                let Some(target) = d.alias_target.as_ref() else {
                    return Vec::new();
                };
                let segs: Vec<String> = target.split("::").map(str::to_string).collect();
                let mut out = Vec::new();
                for t in self.resolve_use_path(d.module, &segs, Ns::Type, walk) {
                    match t {
                        Found::Def(t) => out.extend(self.member(t, name, ns, walk, depth + 1)),
                        Found::External(mut p) => {
                            p.push(name.to_string());
                            out.push(Found::External(p));
                        }
                    }
                }
                distinct(out)
            }
            _ => Vec::new(),
        }
    }
}

impl<'a> Collected<'a> {
    pub(crate) fn variant_named(&self, enum_def: DefId, name: &str) -> Vec<Found> {
        self.members
            .get(&enum_def)
            .into_iter()
            .flatten()
            .filter(|v| self.defs.get(**v).name == name)
            .map(|v| Found::Def(*v))
            .collect()
    }
}

impl<'a> Lookups<'_, 'a> {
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

    /// Resolve a qualified path whose last segment is in the value namespace.
    pub fn lookup_path_value(&self, module: DefId, segs: &[String]) -> Vec<Found> {
        self.resolve_use_path(module, segs, Ns::Value, &mut Walk::new())
    }
}

impl<'a> Collected<'a> {
    /// Phase 2: bind each `impl` to its self type / trait and index impls by type.
    pub fn link_impls(&mut self) {
        let lookups = Lookups::new(self);
        let links: Vec<(Option<DefId>, Option<DefId>)> = self
            .impls
            .iter()
            .map(|i| {
                let ty = lookups
                    .single_def(i.module, &i.type_name)
                    .and_then(|d| lookups.follow_alias(d));
                let tr = i
                    .trait_name
                    .as_deref()
                    .and_then(|t| lookups.single_def(i.module, t));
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
}
