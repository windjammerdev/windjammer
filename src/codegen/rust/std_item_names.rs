//! The Rust name of a std item written by its full path (`std::math::sqrt`), which is how every renamed import reaches
//! the backend (`resolve::by_std_path`): the program's own name for it where its `use .. as ..` stands in the generated
//! file too, and otherwise the path that import stands for.

use crate::codegen::rust::fq_std_path::runtime_path_for_fq_std;
use crate::codegen::rust::stdlib_method_traits::{classify_wj_std_import, WjStdImportKind};
use crate::codegen::rust::CodeGenerator;
use crate::parser::{Item, Statement};
use crate::stdlib_surface::std_functions;
use std::collections::{HashMap, HashSet};

/// The names the renaming imports of one scope give: std path -> the program's name, `None` where the generated Rust has
/// no such `use` (`prints_use`).
type Names = HashMap<String, Option<String>>;

/// The names in scope where code is generated, innermost scope last.
#[derive(Default)]
pub(crate) struct StdItemNames {
    scopes: Vec<Names>,
    /// The std modules that the file or inline module imports by their own names (`use std::http`).
    plain_modules: HashSet<String>,
}

fn names<'u>(uses: impl Iterator<Item = (&'u [String], Option<&'u str>)>) -> Names {
    uses.filter_map(|(path, alias)| {
        crate::resolve::renamed_std_import(path, alias).map(|(alias, path)| {
            let printed = prints_use(&path);
            (path, printed.then(|| alias.to_string()))
        })
    })
    .collect()
}

/// Whether the generated file has a `use` line for this private import: `std::map` is no Rust module, a std module without
/// a Rust side has nothing to import, and a call of a std function is written by its path (or lowered to something else:
/// `random::range` is the runtime's `int_range`), so there may be no Rust function to import.
pub(crate) fn prints_use(path: &str) -> bool {
    let skipped = || {
        matches!(
            classify_wj_std_import(path.strip_prefix("std::").unwrap_or(path)),
            WjStdImportKind::Skip
        )
    };
    !std_functions::declares_path(path) && (rust_type_behind(path).is_some() || !skipped())
}

impl StdItemNames {
    /// The scope of a file, or of an inline module, which sees none of the names around it. Returns what to `restore`.
    pub(crate) fn enter_module(&mut self, items: &[Item<'_>]) -> Self {
        let uses = items.iter().filter_map(|i| match i {
            Item::Use { path, alias, .. } => Some((path.as_slice(), alias.as_deref())),
            _ => None,
        });
        let plain_modules = uses
            .clone()
            .filter(|(path, alias)| alias.is_none() && path.len() == 2 && path[0] == "std")
            .map(|(path, _)| path[1].clone())
            .collect();
        std::mem::replace(
            self,
            Self {
                scopes: vec![names(uses)],
                plain_modules,
            },
        )
    }

    /// The scope of a block; `leave_block` ends it.
    pub(crate) fn enter_block(&mut self, stmts: &[&Statement<'_>]) {
        let uses = stmts.iter().filter_map(|s| match s {
            Statement::Use { path, alias, .. } => Some((path.as_slice(), alias.as_deref())),
            _ => None,
        });
        self.scopes.push(names(uses));
    }

    pub(crate) fn leave_block(&mut self) {
        self.scopes.pop();
    }

    /// Is `use std::<module> as <alias>` what brings the module's types into scope? A program names them as soon as it
    /// imports the module (`Response` with `use std::http`), under whatever name; the plain import, if any, prints them.
    pub(crate) fn alias_brings_types(&self, module: &str, alias: &str) -> bool {
        let names = |scope: &Names| {
            scope
                .get(&format!("std::{module}"))
                .is_some_and(|name| name.as_deref() == Some(alias))
        };
        !self.plain_modules.contains(module) && self.scopes.last().is_some_and(names)
    }

    /// Does the called `name` stand for the std function `path` (`std::test::assert`): written whole, or through the
    /// module that this file imports by its own name?
    pub(crate) fn calls(&self, name: &str, path: &str) -> bool {
        let name = name.replace('.', "::");
        let through_module = || {
            let (module, _) = name.split_once("::")?;
            Some(self.plain_modules.contains(module) && path.strip_prefix("std::")? == name)
        };
        name == path || through_module().unwrap_or(false)
    }

    /// The innermost import whose item `path` is or starts with: its std path and the program's name for it.
    fn import_of<'p>(&self, path: &'p str) -> Option<(&'p str, Option<&str>)> {
        self.scopes.iter().rev().find_map(|scope| {
            prefixes(path).find_map(|p| scope.get(p).map(|name| (p, name.as_deref())))
        })
    }
}

/// `path` and every shorter path it starts with, longest first: `a::b<T>::c` -> `a::b<T>::c`, `a::b`, `a`.
fn prefixes(path: &str) -> impl Iterator<Item = &str> {
    let generic = path.find('<').unwrap_or(path.len());
    let ends = path[..generic].rmatch_indices("::").map(|(at, _)| at);
    std::iter::once(path.len())
        .chain((generic < path.len()).then_some(generic))
        .chain(ends)
        .map(|end| &path[..end])
}

/// The Rust path `use <std path>` imports: `std::math::sqrt` -> `windjammer_runtime::math::sqrt`.
pub(crate) fn imported_rust_path(path: &str) -> String {
    let Some(rest) = path.strip_prefix("std::") else {
        return path.to_string();
    };
    if let Some(rust) = rust_type_behind(path) {
        return rust;
    }
    let (module, item) = rest
        .split_once("::")
        .map_or((rest, None), |(module, item)| (module, Some(item)));
    match classify_wj_std_import(module) {
        WjStdImportKind::Runtime { rust_stem } => {
            format!(
                "windjammer_runtime::{rust_stem}{}",
                item.map(|i| format!("::{i}")).unwrap_or_default()
            )
        }
        WjStdImportKind::RustStd | WjStdImportKind::Skip => path.to_string(),
    }
}

/// The std module that a `use std::..` brings in by its own name: a renamed item (`use std::math::sqrt as root`) brings
/// none, and a type of the prelude is no module.
pub(crate) fn module_brought_by<'p>(path: &'p [String], alias: Option<&str>) -> Option<&'p String> {
    let renamed_item = path.len() > 2 && crate::resolve::renamed_std_import(path, alias).is_some();
    path.get(1)
        .filter(|module| !renamed_item && module.starts_with(|c: char| c.is_ascii_lowercase()))
}

/// The Rust type that a type of std wraps, by its declaration: `std::map::Map` is `struct Map<K, V> { inner: RustHashMap<K, V> }`
/// beside `use std::collections::HashMap as RustHashMap`, so the generated Rust uses `std::collections::HashMap`.
pub(crate) fn rust_type_behind(path: &str) -> Option<String> {
    let mut names = path.splitn(4, "::");
    let (std, module, ty) = (names.next()?, names.next()?, names.next()?);
    let rust = std_functions::wrapped_type(&format!("{std}::{module}::{ty}"))?;
    let rest = names.next().map(|rest| format!("::{rest}"));
    Some(format!("{rust}{}", rest.unwrap_or_default()))
}

impl CodeGenerator<'_> {
    /// `name` as the generated Rust spells it when it is a full std path; any other name comes back as it is.
    pub(crate) fn spell_std_item(&self, name: &str) -> String {
        self.std_item_name(name).unwrap_or_else(|| name.to_string())
    }

    /// The std module `module` as a path in the generated file: the program's name for it, or the Rust module behind it.
    fn spell_std_module(&self, module: &str) -> String {
        let path = format!("std::{module}");
        self.std_item_name(&path)
            .unwrap_or_else(|| imported_rust_path(&path))
    }

    /// The path of the runtime's function `rt_method`, called as `called`: `math.sqrt`, `math::sqrt` or, where the program
    /// uses the word `math` for something else, `std::math::sqrt`.
    pub(crate) fn runtime_function_path(&self, called: &str, rt_method: &str) -> String {
        let normalized = called.replace('.', "::");
        let std_item = normalized.strip_prefix("std::");
        let module = std_item
            .unwrap_or(&normalized)
            .rsplit_once("::")
            .map_or("random", |(module, _)| module);
        match std_item {
            Some(_) => format!("{}::{rt_method}", self.spell_std_module(module)),
            None => format!("{module}::{rt_method}"),
        }
    }

    pub(crate) fn std_item_name(&self, name: &str) -> Option<String> {
        if !name.starts_with("std::") {
            return None;
        }
        let Some((path, alias)) = self.std_item_names.import_of(name) else {
            return runtime_path_for_fq_std(name);
        };
        let rest = &name[path.len()..];
        match alias.filter(|a| !(rest.is_empty() && self.is_local_value(a))) {
            Some(alias) => Some(format!("{alias}{rest}")),
            None => Some(format!("{}{rest}", imported_rust_path(path))),
        }
    }

    /// The traits the file has to import, sorted: one named by its full std path is in scope as it is.
    pub(crate) fn traits_to_import(&self) -> Vec<&String> {
        let mut traits: Vec<_> = self
            .needs_trait_imports
            .iter()
            .filter(|t| !t.starts_with("std::"))
            .collect();
        traits.sort();
        traits
    }

    fn is_local_value(&self, name: &str) -> bool {
        self.current_function_params.iter().any(|p| p.name == name)
            || self.local_variable_scopes.iter().any(|s| s.contains(name))
    }
}

#[cfg(test)]
mod tests {
    use super::{imported_rust_path, prefixes};

    #[test]
    fn a_path_starts_with_each_shorter_path() {
        assert_eq!(
            prefixes("std::m::T<a::b>").collect::<Vec<_>>(),
            ["std::m::T<a::b>", "std::m::T", "std::m", "std"]
        );
        assert_eq!(
            prefixes("std::m::f").collect::<Vec<_>>(),
            ["std::m::f", "std::m", "std"]
        );
    }

    #[test]
    fn an_import_stands_for_one_rust_path() {
        for (std, rust) in [
            ("std::math::sqrt", "windjammer_runtime::math::sqrt"),
            ("std::math", "windjammer_runtime::math"),
            ("std::csv::parse", "windjammer_runtime::csv_mod::parse"),
            ("std::fs::read", "windjammer_runtime::fs::read"),
            ("std::map::Map", "std::collections::HashMap"),
            ("std::map::OrderedSet", "std::collections::BTreeSet"),
            ("std::collections::HashMap", "std::collections::HashMap"),
            ("std::fmt::Display", "std::fmt::Display"),
        ] {
            assert_eq!(imported_rust_path(std), rust, "{std}");
        }
    }
}
