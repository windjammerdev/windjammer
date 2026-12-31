//! The names a file brings into scope with `use`, by declaration: `use crate::m::f` and
//! `use crate::m::{A, f}` make the bare name `f` stand for the path `m::f` (C3 identity: a bare
//! call to an imported name calls that definition, whatever else shares its name).

use std::collections::{HashMap, HashSet};

use super::ast::core::Item;

/// Bare name -> the module path it names, with a leading `crate::` dropped (`list_items` ->
/// `usecases::list_items`). Aliased imports (`use m::f as g`) map `g`. Glob imports add nothing.
pub fn imported_paths(items: &[Item<'_>]) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for item in items {
        let Item::Use { path, alias, .. } = item else { continue };
        let joined = path.join("::");
        let joined = joined.strip_prefix("crate::").unwrap_or(&joined);
        match joined.split_once("::{") {
            Some((module, rest)) => {
                for name in rest.trim_end_matches('}').split(',').map(str::trim).filter(|n| !n.is_empty() && *n != "*") {
                    out.insert(name.to_string(), format!("{module}::{name}"));
                }
            }
            None => {
                let Some((_, last)) = joined.rsplit_once("::") else { continue };
                if last != "*" {
                    out.insert(alias.clone().unwrap_or_else(|| last.to_string()), joined.to_string());
                }
            }
        }
    }
    out
}

/// The paths a file imports everything from (`use crate::shapes::Round::*` -> `shapes::Round`): modules, and enums whose
/// variants it then names without the enum.
pub fn glob_imported_paths(items: &[Item<'_>]) -> Vec<String> {
    let globs = items.iter().filter_map(|item| match item {
        Item::Use { path, .. } => path.join("::").strip_suffix("::*").map(str::to_string),
        _ => None,
    });
    globs.map(|p| p.strip_prefix("crate::").or_else(|| p.strip_prefix("self::")).unwrap_or(&p).to_string()).collect()
}

/// What a file's own text says a bare call can name: the functions it declares, and the modules it imports by `*`.
#[derive(Debug, Clone, Default)]
pub struct FileScope {
    functions: HashSet<String>,
    globs: Vec<String>,
}

impl FileScope {
    pub fn of(items: &[Item<'_>]) -> Self {
        let mut scope = FileScope::default();
        for item in items {
            match item {
                Item::Function { decl, .. } => {
                    scope.functions.insert(decl.name.clone());
                }
                Item::Use { path, .. } => scope.globs.extend(glob_module(path)),
                _ => {}
            }
        }
        scope
    }

    pub fn declares(&self, function: &str) -> bool {
        self.functions.contains(function)
    }

    /// The paths `name` has in the modules the file imports by `*` (`shapes::area`).
    pub fn glob_paths<'s>(&'s self, name: &'s str) -> impl Iterator<Item = String> + 's {
        self.globs
            .iter()
            .map(move |module| format!("{module}::{name}"))
    }
}

/// The path a `use` statement gives the bare `name`: by naming it, by renaming to it, or by `*`.
pub fn path_given_to(name: &str, path: &[String], alias: &Option<String>) -> Option<String> {
    if let Some(module) = glob_module(path) {
        return Some(format!("{module}::{name}"));
    }
    let item = Item::Use {
        path: path.to_vec(),
        alias: alias.clone(),
        is_pub: false,
        location: None,
    };
    imported_paths(std::slice::from_ref(&item)).remove(name)
}

/// The module `use module::*` names, with a leading `crate::` dropped.
fn glob_module(path: &[String]) -> Option<String> {
    let joined = path.join("::");
    let module = joined.strip_suffix("::*")?;
    Some(module.strip_prefix("crate::").unwrap_or(module).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(src: &str) -> &'static crate::parser::Program<'static> {
        let mut lexer = crate::lexer::Lexer::new(src);
        let parser = Box::leak(Box::new(crate::parser::Parser::new(lexer.tokenize_with_locations())));
        Box::leak(Box::new(parser.parse().expect("parse")))
    }

    fn paths(src: &str) -> HashMap<String, String> {
        imported_paths(&parsed(src).items)
    }

    #[test]
    fn plain_braced_and_aliased_imports_name_their_paths() {
        let p = paths("use crate::ops::double\nuse crate::usecases::{Deps, list_items}\nuse crate::m::f as g\nfn main() {}\n");
        assert_eq!(p.get("double").map(String::as_str), Some("ops::double"));
        assert_eq!(p.get("list_items").map(String::as_str), Some("usecases::list_items"));
        assert_eq!(p.get("Deps").map(String::as_str), Some("usecases::Deps"));
        assert_eq!(p.get("g").map(String::as_str), Some("m::f"));
        assert!(!p.contains_key("f"));
    }

    #[test]
    fn a_glob_import_names_what_it_opens() {
        let program = parsed("use crate::shapes::Round::*\nuse std::fs::*\nuse self::ops::*\nuse ops::double\nfn main() {}\n");
        assert_eq!(glob_imported_paths(&program.items), ["shapes::Round", "std::fs", "ops"]);
    }
}
