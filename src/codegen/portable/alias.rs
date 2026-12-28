//! What a type name means: a type the program declares, a `type Name<P..> = Target` alias (expanded wherever a type is resolved,
//! `ty::from_ast`), or a type `std/rust_core.wji` declares. The program's own declaration wins over std's of the same name.
//!
//! The table is built once per `lower_program` call, lives in the `ItemEnv` and is passed explicitly to every
//! resolution site (no global or thread-local state), so lowering is a pure function of its input program.

use super::ty::{from_ast, Ty};
use crate::parser::{Item, Program, Type};
use crate::resolve::{expand_use, Binding};
use crate::stdlib_surface::lowering::{LoweringTable, PortableType};
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::ops::Not;

#[derive(Debug, Clone)]
struct Alias {
    params: Vec<String>,
    target: Type,
}

/// The type names (aliases included) and module names declared in one program (including nested modules), and std's declarations.
#[derive(Debug)]
pub struct Aliases {
    table: HashMap<String, Alias>,
    modules: HashSet<String>,
    /// The structs, enums and traits the program declares.
    declared: HashSet<String>,
    /// The names its imports bring in; `None` when a `*` import brings in names that are not written.
    imported: Option<HashSet<String>>,
    /// The std types and what they are on the portable targets.
    std: &'static LoweringTable,
    /// Expansion depth of the alias being resolved (cyclic aliases stop at a fixed depth).
    depth: Cell<usize>,
}

impl Default for Aliases {
    /// No program: std's names alone.
    fn default() -> Aliases {
        Aliases::of_std(crate::ir::stdlib_tables::shared_lowering())
    }
}

impl Aliases {
    /// The names std declares, and no program's.
    pub fn of_std(std: &'static LoweringTable) -> Aliases {
        Aliases {
            table: HashMap::new(),
            modules: HashSet::new(),
            declared: HashSet::new(),
            imported: Some(HashSet::new()),
            std,
            depth: Cell::new(0),
        }
    }

    pub fn from_program(program: &Program, std: &'static LoweringTable) -> Aliases {
        let mut a = Aliases::of_std(std);
        collect(&program.items, &mut a.table);
        collect_modules(&program.items, &mut a.modules);
        collect_types(&program.items, &mut a.declared);
        collect_imports(&program.items, &mut a.imported);
        a
    }

    /// The program's own type `name<args>`: the struct, enum or trait it declares, or what its alias stands for.
    pub fn own_type(&self, name: &str, args: &[Ty], generics: &[String]) -> Option<Ty> {
        if self.declared.contains(name) {
            return Some(Ty::Adt(name.to_string(), args.to_vec()));
        }
        self.expand(name, args, generics)
    }

    /// A type name in `t` that means nothing: the program neither declares nor imports it, and std declares no type of that name.
    /// A path (`fmt::Error`) is not looked into, and nothing is said of a program with a `*` import.
    pub fn undeclared_type(&self, t: &Type, generics: &[String]) -> Option<String> {
        let any = |ts: &[Type]| ts.iter().find_map(|t| self.undeclared_type(t, generics));
        let named = |n: &str| {
            let unknown = matches!(
                from_ast(&Type::Custom(n.to_string()), generics, self),
                Ty::Adt(..)
            ) && !self.declared.contains(n)
                && !n.contains("::")
                && n != "Self"
                && self.std.declares(n).not()
                && self
                    .imported
                    .as_ref()
                    .is_some_and(|names| !names.contains(n));
            unknown.then(|| n.to_string())
        };
        match t {
            Type::Custom(n) => named(n),
            Type::Parameterized(n, args) => named(n).or_else(|| any(args)),
            Type::Option(a)
            | Type::Vec(a)
            | Type::Array(a, _)
            | Type::Reference(a)
            | Type::MutableReference(a) => self.undeclared_type(a, generics),
            Type::Result(a, b) => self
                .undeclared_type(a, generics)
                .or_else(|| self.undeclared_type(b, generics)),
            Type::Tuple(ts) => any(ts),
            _ => None,
        }
    }

    /// The std type `name` means: `None` when std declares no portable type of that name or the program declares its own.
    pub fn std_type(&self, name: &str) -> Option<PortableType> {
        if self.declared.contains(name) || self.table.contains_key(name) {
            return None;
        }
        self.std.portable_type(name)
    }

    pub fn is_module(&self, name: &str) -> bool {
        self.modules.contains(name)
    }

    /// `geo::inner::one` -> `one`, `shapes::Color::Red` -> `Color::Red`: the leading segments that
    /// name modules of the program are dropped (portable modules are flat: items of all modules share
    /// one namespace). `None` when no leading segment is a module.
    pub fn strip_modules(&self, path: &str) -> Option<String> {
        let segs: Vec<&str> = path.split("::").collect();
        let n = segs
            .iter()
            .take(segs.len().saturating_sub(1))
            .take_while(|s| self.modules.contains(**s) || matches!(**s, "self" | "super" | "crate"))
            .count();
        (n > 0).then(|| segs[n..].join("::"))
    }

    /// Expand `name<args>` if it is an alias. Cyclic aliases stop at a fixed depth (`Unknown`).
    pub fn expand(&self, name: &str, args: &[Ty], generics: &[String]) -> Option<Ty> {
        let alias = self.table.get(name)?;
        if self.depth.get() > 32 {
            return Some(Ty::Unknown);
        }
        self.depth.set(self.depth.get() + 1);
        let mut scope: Vec<String> = generics.to_vec();
        scope.extend(alias.params.iter().cloned());
        let t = from_ast(&alias.target, &scope, self);
        self.depth.set(self.depth.get() - 1);
        Some(if alias.params.is_empty() { t } else { t.subst(&alias.params, args) })
    }

    /// The nominal type an alias names (`type A = P` -> `P`), for `A { .. }` and `A::new()`.
    pub fn nominal(&self, name: &str) -> Option<String> {
        match self.expand(name, &[], &[])? {
            Ty::Adt(n, _) => Some(n),
            _ => None,
        }
    }
}

fn collect_modules(items: &[Item], out: &mut HashSet<String>) {
    for item in items {
        if let Item::Mod { name, items, .. } = item {
            out.insert(name.clone());
            collect_modules(items, out);
        }
    }
}

fn collect_types(items: &[Item], out: &mut HashSet<String>) {
    for item in items {
        match item {
            Item::Struct { decl, .. } => out.insert(decl.name.clone()),
            Item::Enum { decl, .. } => out.insert(decl.name.clone()),
            Item::Trait { decl, .. } => out.insert(decl.name.clone()),
            Item::Mod { items, .. } => {
                collect_types(items, out);
                continue;
            }
            _ => continue,
        };
    }
}

/// The names the `use` items of `items` bind, or `None` once one of them is a `*` import.
fn collect_imports(items: &[Item], out: &mut Option<HashSet<String>>) {
    for item in items {
        match item {
            Item::Use {
                path,
                alias,
                is_pub,
                location,
            } => {
                for decl in expand_use(path, alias, *is_pub, location) {
                    match decl.binding {
                        Binding::Named(name) => out
                            .iter_mut()
                            .for_each(|names| names.extend([name.clone()])),
                        Binding::Glob => *out = None,
                    }
                }
            }
            Item::Mod { items, .. } => collect_imports(items, out),
            _ => {}
        }
    }
}

fn collect(items: &[Item], out: &mut HashMap<String, Alias>) {
    for item in items {
        match item {
            Item::TypeAlias { name, target, .. } => {
                out.insert(name.clone(), Alias { params: alias_params(item), target: target.clone() });
            }
            Item::Mod { items, .. } => collect(items, out),
            _ => {}
        }
    }
}

/// The alias's own generic parameters (`type Pair<T> = (T, T)`).
fn alias_params(item: &Item) -> Vec<String> {
    match item {
        Item::TypeAlias { type_params, .. } => type_params.iter().map(|t| t.name.clone()).collect(),
        _ => Vec::new(),
    }
}
