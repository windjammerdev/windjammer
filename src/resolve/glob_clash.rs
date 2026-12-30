//! A program definition that clashes with a name a std glob brings into the same module, and a used name two globs
//! offer (WJ0215).
//!
//! `use std::math::*` next to `fn sqrt` in one module: lookup takes the module's own item first (`lookup_scope`), so the
//! std function is never compared and `sqrt` silently means the program's. The rule makes that an error instead: every
//! name a module-level `use std::<module>::*` brings in must not also be a definition the module itself declares. The
//! resolver cannot read std's tables, so the caller
//! says which names a std module declares and in which namespace (`declared`, [`StdName`]), as [`super::Meanings`]
//! takes its judge.
//!
//! Not judged: a name the module binds by an explicit named import (`use std::math::sqrt`, `use models::Value`), which
//! beats any glob; a glob in a function body (bodies are not module scopes); `use std::*` (std's modules, not items);
//! a declared prelude name (`Duration`, `println`), which an outside glob never brings in (`lookup_globs`);
//! the program's modules (a module is a namespace, not an item a call or a type can mean).
//!
//! The rule above is about the module's own definitions. A name two or more module-level globs offer is judged where the
//! program uses it (`glob_use_clashes`): two program globs (`use a::*` and `use b::*`, both with a `pick`), two std globs
//! (`use std::strings::*` and `use std::regex::*`, both declaring `split`) or one of each. Lookup would take one of them
//! by a rule the reader cannot see (the program's over std's, the last std glob over the others), so the use is an
//! error (WJ0215) at the place it is written. A name the program never uses is fine, whatever its globs offer.

use super::def::{DefId, DefKind};
use super::lookup::{accepts, Found, Ns};
use super::lookup_walk::{Lookups, Walk};
use super::prelude::{is_prelude_type, is_prelude_value};
use super::uses::Binding;
use crate::source_map::Location;
use std::collections::{HashMap, HashSet};

/// A name std module declares: `ns` is its namespace (a function a value, a type a type), `None` when the tables do
/// not say (an item that may be a type, a trait or a constant), which counts in both.
pub type StdName = (String, Option<Ns>);

/// A name a body looks up in its module's scope (not a local), where it is written: the head of `f(..)`, `f` or `a::f`,
/// a type name in a signature, annotation or struct literal, and a variant in a pattern.
#[derive(Debug, Clone)]
pub struct NameUse {
    pub module: DefId,
    pub name: String,
    pub ns: Ns,
    pub location: Option<Location>,
}

/// What one module-level glob offers for a name: `path` (`a::pick`, `std::strings::split`) through `use <glob>::*`.
#[derive(Debug, Clone, PartialEq)]
pub struct GlobOffer {
    pub path: String,
    pub glob: String,
    pub glob_location: Option<Location>,
}

/// A use of `name` (at `location`, in `module`) that two or more module-level globs offer: `offers`, in the order the
/// globs are written.
#[derive(Debug, Clone)]
pub struct GlobUseClash {
    pub module: DefId,
    pub name: String,
    pub location: Option<Location>,
    pub offers: Vec<GlobOffer>,
}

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
    pub fn std_glob_clashes(&self, declared: impl Fn(&str) -> Vec<StdName>) -> Vec<StdGlobClash> {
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
                let mut names: Vec<String> =
                    declared(&std_module).into_iter().map(|(n, _)| n).collect();
                names.dedup();
                for name in names {
                    if named.contains(&name.as_str()) {
                        continue;
                    }
                    // a glob of a module outside the program never brings in a declared prelude name (`lookup_globs`),
                    // so the program's `Duration` or `println` shadows nothing the glob provides
                    if is_prelude_type(&name) || is_prelude_value(&name) {
                        continue;
                    }
                    for def in self.own_defs_named(module, &name) {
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

    /// `module`'s own definitions named `name`, in either namespace. What another glob of the program brings in is not
    /// one: two globs offering a name are judged where it is used (`glob_use_clashes`).
    fn own_defs_named(&self, module: DefId, name: &str) -> Vec<DefId> {
        let mut defs: Vec<DefId> = self.modules[&module]
            .items
            .get(name)
            .into_iter()
            .flatten()
            .copied()
            .filter(|d| !matches!(self.defs.get(*d).kind, DefKind::Module | DefKind::Impl))
            .collect();
        defs.sort();
        defs.dedup();
        defs
    }

    /// Every use of a name that two or more module-level globs offer, each place once, in the order the bodies are walked.
    /// `declared(m)` lists the names `std::m` declares, as for [`Self::std_glob_clashes`]. Only a module with two globs
    /// can have one, so without such a module the bodies are not walked.
    pub fn glob_use_clashes(&self, declared: impl Fn(&str) -> Vec<StdName>) -> Vec<GlobUseClash> {
        let crowded = self
            .modules
            .values()
            .any(|s| s.uses.iter().filter(|u| u.binding == Binding::Glob).count() >= 2);
        if !crowded {
            return Vec::new();
        }
        let mut declared_by: HashMap<String, Vec<StdName>> = HashMap::new();
        let mut offers_of: HashMap<(DefId, String, Ns), Vec<GlobOffer>> = HashMap::new();
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for u in super::walk::resolve_bodies(self).names {
            let key = (u.module, u.name.clone(), u.ns);
            if !offers_of.contains_key(&key) {
                let offers = self.glob_offers(u.module, &u.name, u.ns, &mut |m| {
                    declared_by
                        .entry(m.to_string())
                        .or_insert_with(|| declared(m))
                        .clone()
                });
                offers_of.insert(key.clone(), offers);
            }
            let offers = &offers_of[&key];
            let place = u
                .location
                .as_ref()
                .map(|l| (l.file.clone(), l.line, l.column));
            if offers.len() >= 2 && seen.insert((key, place)) {
                out.push(GlobUseClash {
                    module: u.module,
                    name: u.name,
                    location: u.location,
                    offers: offers.clone(),
                });
            }
        }
        out
    }

    /// What each module-level glob of `module` offers for `name` in `ns`, one entry per distinct meaning: a program glob
    /// the definitions its module has of the name, a std glob the std path when std declares the name. Nothing when the
    /// module's own item or a named import binds the name, which beats every glob.
    fn glob_offers(
        &self,
        module: DefId,
        name: &str,
        ns: Ns,
        declared: &mut dyn FnMut(&str) -> Vec<StdName>,
    ) -> Vec<GlobOffer> {
        let scope = &self.modules[&module];
        let own = scope
            .items
            .get(name)
            .is_some_and(|ds| ds.iter().any(|d| accepts(self.defs.get(*d), ns)));
        if own
            || scope
                .uses
                .iter()
                .any(|u| u.binding == Binding::Named(name.to_string()))
        {
            return Vec::new();
        }
        // a glob of a module outside the program never brings in a declared prelude name (`lookup_globs`)
        let prelude = match ns {
            Ns::Type => is_prelude_type(name),
            Ns::Value => is_prelude_value(name),
        };
        let mut out: Vec<GlobOffer> = Vec::new();
        for glob in scope.uses.iter().filter(|u| u.binding == Binding::Glob) {
            let written = format!("{}::*", glob.segments.join("::"));
            let mut paths = Vec::new();
            for target in self.resolve_type_path(module, &glob.segments) {
                match target {
                    Found::Def(d) => {
                        for f in self.member(d, name, ns, &mut Walk::new(), 0) {
                            if let Found::Def(m) = f {
                                paths.push(self.defs.get(m).path.clone());
                            }
                        }
                    }
                    Found::External(p) if p.len() == 2 && p[0] == "std" && !prelude => {
                        // a std function is no type and a std type no value: only a name of the use's namespace
                        if declared(&p[1])
                            .iter()
                            .any(|(n, k)| n == name && k.is_none_or(|k| k == ns))
                        {
                            paths.push(format!("std::{}::{name}", p[1]));
                        }
                    }
                    Found::External(_) => {}
                }
            }
            for path in paths {
                if !out.iter().any(|o| o.path == path) {
                    out.push(GlobOffer {
                        path,
                        glob: written.clone(),
                        glob_location: glob.location.clone(),
                    });
                }
            }
        }
        out
    }
}
