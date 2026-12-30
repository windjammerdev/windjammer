//! Which type a written name means where std has one of that name too. `Map<string, int>` is std's map in one module and
//! the program's own `struct Map` in the next: the declarations and imports in scope decide. The answer is a [`StdType`]
//! or "not one of those"; nothing after this step compares the name.

use super::collect::Collected;
use super::def::DefId;
use super::lookup::{Found, Guard, Ns, EXTERN_ROOTS};
use super::prelude::is_prelude_type;
use super::trait_names::{each_module, uses};
use super::uses::Binding;
use super::ParsedFile;
use crate::parser::ast::core::Item;
use crate::stdlib_surface::std_types::StdType;
use std::collections::{BTreeMap, BTreeSet};

/// What the names of std's types mean in one module, where the module or its package says anything about them.
#[derive(Debug, Default, PartialEq, Eq)]
struct Module {
    /// A name -> what it means here; `None` for a type of the program or of another package.
    types: BTreeMap<String, Option<StdType>>,
    /// The std modules imported here: the name they have -> their path (`use std::map`: `map` -> `std::map`).
    std_modules: BTreeMap<String, String>,
    /// The types that the module imports by name (`use std::map::Map`).
    imported: BTreeSet<StdType>,
    /// The names that a type of another module of the package has, and that do not mean that one here.
    declared_elsewhere: BTreeSet<StdType>,
}

/// What the type names written in one file mean, by inline module path (empty for the file itself).
#[derive(Debug, Default, PartialEq, Eq)]
pub struct TypeNames {
    modules: BTreeMap<Vec<String>, Module>,
}

impl TypeNames {
    /// The std type that `written` means in the inline module `module` of the file, type arguments left out: a name, or a
    /// path (`map::Map`, `std::map::Map`). `None` for any other type.
    ///
    /// A name that neither the module nor its package says anything about is std's: `wj check` refuses it where it takes
    /// an import, so it is always in scope, or belongs to a type inferred from a declaration in another module.
    pub fn std_type(&self, module: &[String], written: &str) -> Option<StdType> {
        let path = written.split('<').next()?.trim().replace('.', "::");
        let here = self.modules.get(module);
        let Some((head, rest)) = path.split_once("::") else {
            let known = here.and_then(|m| m.types.get(&path));
            return known.copied().unwrap_or_else(|| StdType::from_name(&path));
        };
        match here.and_then(|m| m.std_modules.get(head)) {
            Some(std_module) => StdType::from_path(&format!("{std_module}::{rest}")),
            None => StdType::from_path(&path),
        }
    }

    /// Does the inline module `module` of the file import the std type `t` under its own name?
    pub fn imports(&self, module: &[String], t: StdType) -> bool {
        self.modules
            .get(module)
            .is_some_and(|m| m.imported.contains(&t))
    }
}

impl TypeNames {
    /// Can an inferred type called `name` be one that another module of the package declares, though the name does not
    /// mean that one in the inline module `module`? Then spelling it here could name the wrong type.
    pub fn is_declared_elsewhere(&self, module: &[String], name: &str) -> bool {
        let here = self.modules.get(module);
        StdType::from_name(name)
            .is_some_and(|t| here.is_some_and(|m| m.declared_elsewhere.contains(&t)))
    }
}

/// The std types whose name a type or trait among `items` has.
pub(super) fn declared_names<'p, 'a>(
    items: &'p [Item<'a>],
) -> impl Iterator<Item = StdType> + use<'p, 'a> {
    items.iter().filter_map(|item| {
        StdType::from_name(match item {
            Item::Struct { decl, .. } => &decl.name,
            Item::Enum { decl, .. } => &decl.name,
            Item::Trait { decl, .. } => &decl.name,
            Item::TypeAlias { name, .. } => name,
            _ => return None,
        })
    })
}

/// The type names of `file`. `taken` are the std types whose name the package declares as a type of its own, in any
/// module; `scopes` gives the scopes of the package, asked for only when a name takes more than its own `use` to tell.
pub(super) fn of_file<'s, 'a: 's>(
    file: &ParsedFile<'_>,
    taken: &BTreeSet<StdType>,
    mut scopes: impl FnMut() -> &'s Collected<'a>,
) -> TypeNames {
    let mut out = TypeNames::default();
    each_module(&file.program.items, &mut Vec::new(), &mut |path, items| {
        let mut module = Module::default();
        let mut asked = taken.clone();
        for import in uses(items) {
            let Binding::Named(name) = &import.binding else {
                continue;
            };
            let target = import.segments.join("::");
            let named = StdType::from_name(name);
            match StdType::from_path(&target) {
                Some(t) if named == Some(t) => {
                    module.imported.insert(t);
                }
                // `use shapes::Map`: std's type only where that module re-exports it
                _ => asked.extend(named),
            }
            if EXTERN_ROOTS.contains(&import.segments[0].as_str()) {
                module.std_modules.insert(name.clone(), target);
            }
        }
        if !asked.is_empty() {
            let scopes = scopes();
            let at = scopes.module_at(&[file.module_path.as_slice(), path].concat());
            if let Some(at) = at {
                for t in asked {
                    let found = scopes.type_named(at, t);
                    if taken.contains(&t) && !matches!(found.as_slice(), [Found::Def(_)]) {
                        module.declared_elsewhere.insert(t);
                    }
                    let meaning = scopes.means_std_type(at, t, &found).then_some(t);
                    module.types.insert(t.name().to_string(), meaning);
                }
            }
        }
        if module != Module::default() {
            out.modules.insert(path.to_vec(), module);
        }
    });
    out
}

impl Collected<'_> {
    /// What the name of `t` means in the scope of `module` itself: a type of the root is not in scope in its child
    /// modules, and neither is one that only the implicit re-export rule would find.
    fn type_named(&self, module: DefId, t: StdType) -> Vec<Found> {
        self.lookup_in_module(module, t.name(), Ns::Type, &mut Guard::explicit_only())
    }

    /// Does the name of `t`, which stands for `found` in `module`, mean `t`, not a type of the program or of another
    /// package?
    fn means_std_type(&self, module: DefId, t: StdType, found: &[Found]) -> bool {
        let of_std = |path: &[String]| StdType::from_path(&path.join("::")) == Some(t);
        match found {
            // out of scope, so an inferred type has the name: one of the program's, unless every program can write it
            [] => is_prelude_type(t.name()),
            [Found::External(path)] if of_std(path) => true,
            // what a glob of another package brings in is not known; what std's does is
            [Found::External(_)] if !self.imports_by_name(module, t.name()) => {
                let mut globs = self.modules[&module].uses.iter();
                globs.any(|u| {
                    u.binding == Binding::Glob
                        && of_std(&[u.segments.as_slice(), &[t.name().to_string()]].concat())
                })
            }
            _ => false,
        }
    }
}

#[cfg(test)]
#[path = "type_names_tests.rs"]
mod tests;
