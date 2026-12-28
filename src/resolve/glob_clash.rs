//! A program definition that clashes with a name a std glob brings into the same module (WJ0215).
//!
//! `use std::math::*` next to `fn sqrt` in one module: lookup takes the module's own item first (`lookup_scope`), so the
//! std function is never compared and `sqrt` silently means the program's. The rule makes that an error instead: every
//! name a module-level `use std::<module>::*` brings in must not also be a program definition in that module, whether the
//! module declares it or another glob of the program brings it in. The resolver cannot read std's tables, so the caller
//! says which names a std module declares (`declared`), as [`super::Meanings`] takes its judge.
//!
//! Not judged: a name the module binds by an explicit named import (`use std::math::sqrt`, `use models::Value`), which
//! beats any glob; a glob in a function body (bodies are not module scopes); `use std::*` (std's modules, not items);
//! a declared prelude name (`Duration`, `println`), which an outside glob never brings in (`lookup_globs`);
//! the program's modules (a module is a namespace, not an item a call or a type can mean).

use super::def::{DefId, DefKind};
use super::lookup::{Found, Ns};
use super::lookup_walk::Lookups;
use super::prelude::{is_prelude_type, is_prelude_value};
use super::uses::Binding;
use crate::source_map::Location;

/// One clash: `def` is what `name` means in `module` today, and the module's `use std::<std_module>::*` (at `glob`)
/// also brings in `std::<std_module>::<name>`.
#[derive(Debug, Clone)]
pub struct StdGlobClash {
    pub module: DefId,
    pub def: DefId,
    pub name: String,
    pub std_module: String,
    pub glob: Option<Location>,
}

impl StdGlobClash {
    /// `std::<module>::<name>`
    pub fn std_path(&self) -> String {
        format!("std::{}::{}", self.std_module, self.name)
    }
}

impl Lookups<'_, '_> {
    /// Every clash of the program, by module then glob then name. `declared(m)` lists the names `std::m` declares
    /// (functions, items and types); a module std declares nothing of brings in nothing to clash with.
    pub fn std_glob_clashes(&self, declared: impl Fn(&str) -> Vec<String>) -> Vec<StdGlobClash> {
        let mut modules: Vec<DefId> = self.modules.keys().copied().collect();
        modules.sort();
        let mut out = Vec::new();
        for module in modules {
            let scope = &self.modules[&module];
            let named: Vec<&str> = scope
                .uses
                .iter()
                .filter_map(|u| match &u.binding {
                    Binding::Named(n) => Some(n.as_str()),
                    Binding::Glob => None,
                })
                .collect();
            for glob in scope.uses.iter().filter(|u| u.binding == Binding::Glob) {
                let Some(std_module) = self.std_module_of_glob(module, &glob.segments) else {
                    continue;
                };
                for name in declared(&std_module) {
                    if named.contains(&name.as_str()) {
                        continue;
                    }
                    // a glob of a module outside the program never brings in a declared prelude name (`lookup_globs`),
                    // so the program's `Duration` or `println` shadows nothing the glob provides
                    if is_prelude_type(&name) || is_prelude_value(&name) {
                        continue;
                    }
                    for def in self.program_defs_named(module, &name) {
                        out.push(StdGlobClash {
                            module,
                            def,
                            name: name.clone(),
                            std_module: std_module.clone(),
                            glob: glob.location.clone(),
                        });
                    }
                }
            }
        }
        out
    }

    /// The std module a glob's path names (`use std::math::*`): one module below `std`, never `std` itself or a type.
    fn std_module_of_glob(&self, module: DefId, segs: &[String]) -> Option<String> {
        match self.resolve_type_path(module, segs).as_slice() {
            [Found::External(p)] if p.len() == 2 && p[0] == "std" => Some(p[1].clone()),
            _ => None,
        }
    }

    /// The program definitions `name` means in `module`, in either namespace: its own items and what its program globs
    /// bring in (a std glob adds only a name from outside, never a definition).
    fn program_defs_named(&self, module: DefId, name: &str) -> Vec<DefId> {
        let mut defs: Vec<DefId> = [Ns::Type, Ns::Value]
            .into_iter()
            .flat_map(|ns| self.lookup(module, name, ns))
            .filter_map(|f| match f {
                Found::Def(d) => Some(d),
                Found::External(_) => None,
            })
            .filter(|d| !matches!(self.defs.get(*d).kind, DefKind::Module | DefKind::Impl))
            .collect();
        defs.sort();
        defs.dedup();
        defs
    }
}
