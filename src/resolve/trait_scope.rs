//! Which traits a module has in scope: the traits whose methods `x.m()` may name there.
//!
//! Decided by declaration and scope, as Rust does: a trait is in scope where it is declared, where a `use` binds it
//! under any name, and where a glob (`use a::*`) brings it in. A glob brings in what the importing module may see: the
//! target's public items, its `pub use`s under whatever name they have there, what the target's own globs bring in, and
//! its private items and imports when the importing module is inside the target (`use super::*`). An item or a named
//! import of the same name hides what a glob would bring.

use super::collect::Collected;
use super::def::{DefId, DefKind};
use super::lookup::{Found, Ns};
use super::uses::{Binding, UseDecl};

impl Collected<'_> {
    /// Is trait `tr` in scope in `module`?
    pub(super) fn trait_in_scope(&self, module: DefId, tr: DefId) -> bool {
        self.defs.get(tr).module == module
            || self.modules.get(&module).is_some_and(|scope| {
                scope
                    .uses
                    .iter()
                    .any(|u| self.use_brings_trait(module, u, tr))
            })
    }

    /// Does the import `u`, written in `module`, bring trait `tr` into scope there?
    fn use_brings_trait(&self, module: DefId, u: &UseDecl, tr: DefId) -> bool {
        let bound_here = |name: &str| {
            self.lookup(module, name, Ns::Type)
                .contains(&Found::Def(tr))
        };
        match &u.binding {
            Binding::Named(name) => bound_here(name),
            Binding::Glob => self
                .names_through_glob(module, module, u, tr, &mut Vec::new())
                .iter()
                .any(|n| bound_here(n)),
        }
    }

    /// Does the import `u`, written in a body of `module`, bring trait `tr` into scope for its block?
    pub(super) fn body_use_brings_trait(&self, module: DefId, u: &UseDecl, tr: DefId) -> bool {
        match &u.binding {
            Binding::Named(_) => self
                .resolve_type_path(module, &u.segments)
                .contains(&Found::Def(tr)),
            Binding::Glob => !self
                .names_through_glob(module, module, u, tr, &mut Vec::new())
                .is_empty(),
        }
    }

    /// The names under which the glob `u`, written in `at`, offers trait `tr` to the module `from`.
    fn names_through_glob(
        &self,
        from: DefId,
        at: DefId,
        u: &UseDecl,
        tr: DefId,
        seen: &mut Vec<DefId>,
    ) -> Vec<String> {
        let mut names = Vec::new();
        for target in self.resolve_type_path(at, &u.segments) {
            if let Found::Def(m) = target {
                if self.defs.get(m).kind == DefKind::Module && !seen.contains(&m) {
                    seen.push(m);
                    names.extend(self.exported_names(from, m, tr, seen));
                }
            }
        }
        names
    }

    /// The names under which module `target` offers trait `tr` to a glob import written in `from`.
    fn exported_names(
        &self,
        from: DefId,
        target: DefId,
        tr: DefId,
        seen: &mut Vec<DefId>,
    ) -> Vec<String> {
        let def = self.defs.get(tr);
        let mut names = Vec::new();
        if def.module == target && self.is_visible_from(def, from) {
            names.push(def.name.clone());
        }
        for u in &self.modules[&target].uses {
            // an import is an item of the module that writes it: private ones are for that module and those inside it
            if !u.is_pub && !self.is_ancestor_or_self(target, from) {
                continue;
            }
            let offered = match &u.binding {
                Binding::Named(name) => vec![name.clone()],
                Binding::Glob => self.names_through_glob(from, target, u, tr, seen),
            };
            names.extend(
                offered
                    .into_iter()
                    .filter(|n| self.lookup(target, n, Ns::Type).contains(&Found::Def(tr))),
            );
        }
        // the lenient re-export of a child module's public items (ADR-0040 retires it; WJ0194 reports the uses)
        if !self.explicit_only.get()
            && self
                .lookup_child_reexports(target, &def.name, Ns::Type, &mut Vec::new())
                .contains(&Found::Def(tr))
        {
            names.push(def.name.clone());
        }
        names
    }
}
