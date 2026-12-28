//! Every struct and enum of a program by the module that declares it, and each module's `use` imports: a type named
//! in a module resolves to its declaration as rustc resolves it, never by its bare name (two modules may each declare
//! a `Config`, and the one a holder means is the one its module sees).

use crate::parser::{EnumVariantData, Item, Type};
use std::collections::{HashMap, HashSet};

/// A struct or enum: the module it is declared in and every type it holds (fields, tuple fields, variant payloads).
pub(crate) struct TypeDeclaration {
    pub module: Vec<String>,
    pub is_struct: bool,
    pub members: Vec<Type>,
}

/// What a type name written in a module refers to.
pub(crate) enum Resolved<'i> {
    /// A declaration of the program, by its key (`module::Name`; the crate root's types have no prefix).
    Declared(String, &'i TypeDeclaration),
    /// More than one declaration could be meant (a bare name the module neither declares nor imports, declared in
    /// two modules): the declaration is unknown.
    Ambiguous,
    /// Not a type of the program (std, a dependency, a generic parameter).
    External,
}

#[derive(Default)]
pub(crate) struct TypeDeclarations {
    declarations: HashMap<String, TypeDeclaration>,
    /// The keys of the declarations carrying each bare name.
    by_leaf: HashMap<String, Vec<String>>,
    /// Per module: the name each `use` binds (its alias or last segment) and the path it names.
    imports: HashMap<Vec<String>, HashMap<String, Vec<String>>>,
    /// Per module: the paths of its glob imports (`use crate::a::*`), without the `*`.
    globs: HashMap<Vec<String>, Vec<Vec<String>>>,
    modules: HashSet<Vec<String>>,
}

fn key(module: &[String], name: &str) -> String {
    module
        .iter()
        .map(String::as_str)
        .chain([name])
        .collect::<Vec<_>>()
        .join("::")
}

impl TypeDeclarations {
    /// Adds the items of the file whose module path is `module` (empty for the crate root), inline modules included.
    pub(crate) fn add_file(&mut self, module: &[String], items: &[Item<'_>]) {
        self.modules.insert(module.to_vec());
        for item in items {
            match item {
                Item::Struct { decl, .. } => {
                    let members = decl
                        .fields
                        .iter()
                        .map(|f| f.field_type.clone())
                        .chain(decl.tuple_fields.iter().flatten().cloned())
                        .collect();
                    self.declare(module, &decl.name, true, members);
                }
                Item::Enum { decl, .. } => {
                    let members = decl
                        .variants
                        .iter()
                        .flat_map(|v| match &v.data {
                            EnumVariantData::Unit => Vec::new(),
                            EnumVariantData::Tuple(ts) => ts.clone(),
                            EnumVariantData::Struct(fs) => {
                                fs.iter().map(|(_, t)| t.clone()).collect()
                            }
                        })
                        .collect();
                    self.declare(module, &decl.name, false, members);
                }
                Item::Use { path, alias, .. } => match (path.split_last(), alias) {
                    (Some((last, prefix)), None) if last == "*" => self
                        .globs
                        .entry(module.to_vec())
                        .or_default()
                        .push(prefix.to_vec()),
                    (Some((last, _)), _) => {
                        let bound = alias.clone().unwrap_or_else(|| last.clone());
                        self.imports
                            .entry(module.to_vec())
                            .or_default()
                            .insert(bound, path.clone());
                    }
                    (None, _) => {}
                },
                Item::Mod { name, items, .. } => {
                    let mut inner = module.to_vec();
                    inner.push(name.clone());
                    self.add_file(&inner, items);
                }
                _ => {}
            }
        }
    }

    fn declare(&mut self, module: &[String], name: &str, is_struct: bool, members: Vec<Type>) {
        let declaration = TypeDeclaration {
            module: module.to_vec(),
            is_struct,
            members,
        };
        let k = key(module, name);
        if self.declarations.insert(k.clone(), declaration).is_none() {
            self.by_leaf.entry(name.to_string()).or_default().push(k);
        }
    }

    /// The key of the declaration of `name` in `module` (the type being declared there).
    pub(crate) fn key_of(module: &[String], name: &str) -> String {
        key(module, name)
    }

    /// The declaration the type name `name` (bare or a path, generic arguments not included) means in `module`.
    pub(crate) fn resolve(&self, module: &[String], name: &str) -> Resolved<'_> {
        let segments: Vec<String> = name.split("::").map(str::to_string).collect();
        let [bare] = segments.as_slice() else {
            return self.resolve_path(module, &segments);
        };
        if let Some(found) = self.declared(&key(module, bare)) {
            return found;
        }
        if let Some(path) = self.imports.get(module).and_then(|m| m.get(bare)) {
            return self.resolve_path(module, path);
        }
        for glob in self.globs.get(module).into_iter().flatten() {
            let mut path = glob.clone();
            path.push(bare.clone());
            if let Resolved::Declared(k, d) = self.resolve_path(module, &path) {
                return Resolved::Declared(k, d);
            }
        }
        self.by_name(bare)
    }

    fn declared(&self, key: &str) -> Option<Resolved<'_>> {
        self.declarations
            .get(key)
            .map(|d| Resolved::Declared(key.to_string(), d))
    }

    /// A bare name no `use` of the module binds: the one declaration carrying it, if there is exactly one.
    fn by_name(&self, bare: &str) -> Resolved<'_> {
        match self.by_leaf.get(bare).map(Vec::as_slice) {
            Some([only]) => self.declared(only).unwrap_or(Resolved::External),
            Some([_, _, ..]) => Resolved::Ambiguous,
            _ => Resolved::External,
        }
    }

    /// A path (`crate::a::Config`, `super::Config`, `a::Config` through `use crate::a`) from `module`.
    fn resolve_path(&self, module: &[String], path: &[String]) -> Resolved<'_> {
        let Some((first, rest)) = path.split_first() else {
            return Resolved::External;
        };
        let absolute: Vec<String> = match first.as_str() {
            "crate" => rest.to_vec(),
            "self" => module.iter().chain(rest).cloned().collect(),
            "super" => {
                let ups = 1 + rest.iter().take_while(|s| *s == "super").count();
                let base = &module[..module.len().saturating_sub(ups)];
                base.iter().chain(&rest[ups - 1..]).cloned().collect()
            }
            _ => match self.imports.get(module).and_then(|m| m.get(first)) {
                Some(imported) if !rest.is_empty() => {
                    return self.resolve_path(
                        module,
                        &imported.iter().chain(rest).cloned().collect::<Vec<_>>(),
                    )
                }
                _ => {
                    let child: Vec<String> = module.iter().chain(path).cloned().collect();
                    if self.modules.contains(&child[..child.len() - 1]) {
                        child
                    } else {
                        path.to_vec()
                    }
                }
            },
        };
        let Some((leaf, owner)) = absolute.split_last() else {
            return Resolved::External;
        };
        if let Some(found) = self.declared(&key(owner, leaf)) {
            return found;
        }
        // a path into the program that names no declaration directly (a re-export): judged by its name
        if self.modules.contains(owner)
            || owner
                .first()
                .is_some_and(|m| self.modules.contains(std::slice::from_ref(m)))
        {
            return self.by_name(leaf);
        }
        Resolved::External
    }
}

/// True when `items` (inline modules included) import a `std::json` path: typed JSON is then part of the program,
/// and every type whose members can be encoded derives `Serialize`/`Deserialize` (ADR-0027).
pub(crate) fn imports_std_json(items: &[Item<'_>]) -> bool {
    items.iter().any(|item| match item {
        Item::Use { path, .. } => path.len() >= 2 && path[0] == "std" && path[1] == "json",
        Item::Mod { items, .. } => imports_std_json(items),
        _ => false,
    })
}
