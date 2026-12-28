//! Which struct a bare name means in one module scope, by Rust's rules for that scope's own `use` items.
//!
//! A struct the scope declares wins, then a name a `use` imports by name (`use vs::Eight`, `use a::{X, Y}`), then a
//! glob (`use vs::*`). Two globs that bring in different structs of one name leave the name ambiguous. Each inline
//! `mod m { .. }` is its own scope: its `use` items bind inside it only. IntInference and the solver's field table
//! (`compiler::crate_struct_scope`) both bind through `bind_scope`, so the two cannot disagree.

use crate::parser::ast::core::Item;
use crate::parser::ast::types::Type;
use std::collections::{BTreeSet, HashMap, HashSet};

/// How one consumer resolves the paths a `use` names.
pub(crate) trait ImportResolver {
    /// `use a::b::Name` (or `use a::b::Name as Alias`; a brace group arrives expanded): the struct key it names, if
    /// a struct.
    fn named(&self, path: &[String]) -> Option<String>;
    /// `use krate::*` where `krate` is a dependency crate with metadata: its key.
    fn dependency_glob(&self, path: &[String]) -> Option<String>;
    /// The structs a dependency crate declares at its root.
    fn dependency_structs(&self, krate: &str) -> Vec<String>;
    /// A project module glob (`use util::*`): bare name -> struct key for each struct it brings in, or None when the
    /// module cannot be read (every crate-glob name of the scope is then ambiguous, never guessed).
    fn project_glob(&self, path: &[String]) -> Option<Vec<(String, String)>>;
    /// Whether `root` (a key's first segment) is a dependency crate.
    fn is_dependency(&self, root: &str) -> bool;
}

/// What one scope's bare struct names mean.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct ScopeBindings {
    /// Bare name -> the struct key it means.
    pub bound: HashMap<String, String>,
    /// Bare name -> the structs two globs bring in under it (sorted).
    pub ambiguous: HashMap<String, Vec<String>>,
    /// The structs the scope declares itself: each wins over every `use` (`declared_struct_names`).
    pub declared: HashSet<String>,
}

impl ScopeBindings {
    /// The field-table key a bare struct `name` means in this scope, the module at `module`: the scope's own
    /// declaration (`module::Name`), else the struct its `use` items bind the name to. None when the scope neither
    /// declares nor imports it (or two globs leave it ambiguous). Every lookup of a bare name made inside the scope (a
    /// literal, a field read, a method receiver) goes through here, so a module's own `struct` is never replaced by a
    /// root import of the same name.
    pub(crate) fn key_for(&self, module: &[String], name: &str) -> Option<String> {
        if self.declared.contains(name) {
            return Some(super::struct_field_registry::qualify_struct_key(
                module, name,
            ));
        }
        self.bound.get(name).cloned()
    }
}

/// The field-table key of what a bare struct name means inside the inline module `module` when that scope binds it to
/// another struct than the file's root scope does (its own `struct`, or a `use` of another crate). A literal written
/// there is typed from this key ahead of the bare one. The braces keep it apart from every real path (`m::Eight`) and
/// from every `*::Eight` suffix or `m::*` prefix scan of the table: `{m::Eight}`.
pub(crate) fn scoped_struct_key(module: &[String], name: &str) -> String {
    format!("{{{}::{name}}}", module.join("::"))
}

/// The struct table as code written inside the inline module `module` sees it: each name that module binds to another
/// struct than the file's root does (its `scoped_struct_key` entry) stands in for the bare name, so every bare lookup
/// made there (a literal, a field read, a receiver, a parameter's type) reads the declaration in scope; an ambiguous
/// name's empty entry stays empty, and every other key is the table's own. None when the module has no scoped entry:
/// the table is then read as it is (the root's binding, or a module that binds the name as the root does).
pub(crate) fn module_struct_view(
    fields: &HashMap<String, HashMap<String, Type>>,
    module: &[String],
) -> Option<HashMap<String, HashMap<String, Type>>> {
    if module.is_empty() {
        return None;
    }
    let scoped: Vec<(String, &HashMap<String, Type>)> = fields
        .iter()
        .filter_map(|(key, entry)| {
            let name = key.rsplit("::").next()?.strip_suffix('}')?;
            (scoped_struct_key(module, name) == *key).then(|| (name.to_string(), entry))
        })
        .collect();
    if scoped.is_empty() {
        return None;
    }
    let mut view = fields.clone();
    for (name, entry) in scoped {
        view.insert(name, entry.clone());
    }
    Some(view)
}

/// The structs `items` declare directly (not in nested modules).
pub(crate) fn declared_struct_names(items: &[Item<'_>]) -> HashSet<String> {
    items
        .iter()
        .filter_map(|item| match item {
            Item::Struct { decl, .. } => Some(decl.name.clone()),
            _ => None,
        })
        .collect()
}

/// Bind the `use` items of one scope (`items`, not recursing into inline modules).
pub(crate) fn bind_scope(items: &[Item<'_>], resolver: &impl ImportResolver) -> ScopeBindings {
    let mut explicit: HashMap<String, String> = HashMap::new();
    let mut crate_globs: HashMap<String, BTreeSet<String>> = HashMap::new();
    let mut project: Vec<(String, String)> = Vec::new();
    let mut unreadable_project_glob = false;
    for item in items {
        let Item::Use { path, alias, .. } = item else {
            continue;
        };
        if path.last().map(String::as_str) == Some("*") {
            if let Some(krate) = resolver.dependency_glob(path) {
                for name in resolver.dependency_structs(&krate) {
                    crate_globs.entry(name).or_default().insert(krate.clone());
                }
            } else {
                match resolver.project_glob(path) {
                    Some(found) => project.extend(found),
                    None => unreadable_project_glob = true,
                }
            }
            continue;
        }
        let grouped = path.iter().any(|segment| segment.contains('{'));
        for one in super::expand_use_group(path) {
            if one.len() < 2 {
                continue;
            }
            if let Some(key) = resolver.named(&one) {
                let name = match alias {
                    Some(a) if !grouped => a.clone(),
                    _ => one.last().cloned().unwrap_or_default(),
                };
                explicit.insert(name, key);
            }
        }
    }
    let declared = declared_struct_names(items);
    let mut bound: HashMap<String, String> = project.into_iter().collect();
    let mut ambiguous: HashMap<String, Vec<String>> = HashMap::new();
    for (name, crates) in crate_globs {
        let mut keys: BTreeSet<String> = crates.iter().map(|c| format!("{c}::{name}")).collect();
        // A project module's struct of the same name (`use util::*` with `util::Eight`) is a second candidate.
        if let Some(project_key) = bound.get(&name) {
            let root = project_key.split("::").next().unwrap_or_default();
            if !(project_key.contains("::") && resolver.is_dependency(root)) {
                keys.insert(project_key.clone());
            }
        }
        if keys.len() == 1 && !unreadable_project_glob {
            bound.insert(name, keys.into_iter().next().unwrap_or_default());
        } else {
            bound.remove(&name);
            ambiguous.insert(name, keys.into_iter().collect());
        }
    }
    bound.extend(explicit.iter().map(|(n, k)| (n.clone(), k.clone())));
    bound.retain(|name, _| !declared.contains(name));
    ambiguous.retain(|name, _| !declared.contains(name) && !explicit.contains_key(name));
    ScopeBindings {
        bound,
        ambiguous,
        declared,
    }
}

/// Every scope of a file, in source order: the root (`[]`, `items`) and each inline module by its path (`["m"]`,
/// `["m", "n"]`) with its own items. Bind each with `bind_scope`, the resolver set to that module.
pub(crate) fn file_scopes<'i, 'ast>(
    items: &'i [Item<'ast>],
) -> Vec<(Vec<String>, &'i [Item<'ast>])> {
    let mut out = Vec::new();
    collect_scopes(items, &mut Vec::new(), &mut out);
    out
}

fn collect_scopes<'i, 'ast>(
    items: &'i [Item<'ast>],
    path: &mut Vec<String>,
    out: &mut Vec<(Vec<String>, &'i [Item<'ast>])>,
) {
    out.push((path.clone(), items));
    for item in items {
        if let Item::Mod {
            name, items: inner, ..
        } = item
        {
            path.push(name.clone());
            collect_scopes(inner, path, out);
            path.pop();
        }
    }
}
