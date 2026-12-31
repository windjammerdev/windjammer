//! Std items that a module of the program, or of a dependency, passes on with `pub use` (`pub use std::math::sqrt as root`):
//! an import of one of them is an import of the std item.

use super::{renamed_std_import, resolved};
use crate::parser::ast::core::{Item, Program};
use std::collections::{HashMap, HashSet};

/// A file of a program: the module path its package starts at (`[]`, or `["dep"]` for a dependency), its own module
/// path, and what it holds.
#[derive(Clone, Copy)]
pub struct ModuleFile<'a> {
    pub package: &'a [String],
    pub module: &'a [String],
    pub program: &'a Program<'static>,
}

/// The std items that modules of a program re-export (`pub use std::math::sqrt as root`): full module path -> std path.
/// It also keeps the full path of every other public name a module declares or passes on, which a glob import of the
/// module brings in beside the re-exports.
#[derive(Default)]
pub struct StdReexports(HashMap<String, String>, HashSet<String>);

impl StdReexports {
    pub fn of<'a>(files: impl Iterator<Item = ModuleFile<'a>> + Clone) -> Self {
        let mut found = Self::default();
        // a re-export of a re-export is found once the module it names is known
        loop {
            let known = found.0.len();
            for file in files.clone() {
                found.read(&file.program.items, file.package, file.module);
            }
            if found.0.len() == known {
                return found;
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    fn read(&mut self, items: &[Item<'static>], package: &[String], module: &[String]) {
        for item in items {
            match item {
                Item::Use {
                    path,
                    alias,
                    is_pub: true,
                    ..
                } => {
                    for (name, path) in named_imports(path, alias.as_deref()) {
                        // a re-export of a re-export is read as the program's own until the module it names is known
                        let key = join(module, &[name]);
                        match self.std_path(&path, package, module) {
                            Some(std) => {
                                self.1.remove(&key);
                                self.0.insert(key, std);
                            }
                            None if !self.0.contains_key(&key) => {
                                self.1.insert(key);
                            }
                            None => {}
                        }
                    }
                }
                Item::Mod { name, items, .. } if !items.is_empty() => {
                    self.1.insert(join(module, std::slice::from_ref(name)));
                    let inner: Vec<String> = module.iter().chain([name]).cloned().collect();
                    self.read(items, package, &inner);
                }
                _ => {
                    if let Some(name) = public_name(item) {
                        self.1.insert(join(module, &[name.to_string()]));
                    }
                }
            }
        }
    }

    /// The std path that `path`, written in `module`, names: std's own, or one that a module of the program re-exports.
    fn std_path(&self, path: &str, package: &[String], module: &[String]) -> Option<String> {
        let segments: Vec<String> = path.split("::").map(str::to_string).collect();
        let (first, rest) = segments.split_first()?;
        if first == "std" {
            return (!rest.is_empty()).then(|| path.to_string());
        }
        written_paths(&segments, package, module)
            .iter()
            .find_map(|path| self.0.get(path).cloned())
    }

    /// The names a glob import of `path` (without its `*`) brings in: each with the std path it stands for, `None` for a
    /// name the program declares.
    fn under(
        &self,
        path: &str,
        package: &[String],
        module: &[String],
    ) -> Vec<(String, Option<String>)> {
        let segments: Vec<String> = path.split("::").map(str::to_string).collect();
        let bases = written_paths(&segments, package, module);
        let of = |base: &String| -> Vec<(String, Option<String>)> {
            let name_of = |key: &str| {
                let name = key.strip_prefix(base.as_str())?.strip_prefix("::")?;
                (!name.contains("::")).then(|| name.to_string())
            };
            let std = self
                .0
                .iter()
                .filter_map(|(key, std)| Some((name_of(key)?, Some(std.clone()))));
            let own = self.1.iter().filter_map(|key| Some((name_of(key)?, None)));
            std.chain(own).collect()
        };
        bases
            .iter()
            .map(of)
            .find(|names| !names.is_empty())
            .unwrap_or_default()
    }
}

/// The full module paths that `segments`, written in `module`, can stand for, the nearest first.
fn written_paths(segments: &[String], package: &[String], module: &[String]) -> Vec<String> {
    let Some((first, rest)) = segments.split_first() else {
        return Vec::new();
    };
    match first.as_str() {
        "crate" => vec![join(package, rest)],
        "self" => vec![join(module, rest)],
        "super" => {
            let up = 1 + rest.iter().take_while(|s| *s == "super").count();
            vec![join(
                &module[..module.len().saturating_sub(up)],
                &rest[up - 1..],
            )]
        }
        _ => vec![
            join(module, segments),
            join(package, segments),
            segments.join("::"),
        ],
    }
}

/// The name a public item declares; a trait, static or bound alias has no visibility of its own and counts as public.
fn public_name<'i>(item: &'i Item<'_>) -> Option<&'i str> {
    let public = match item {
        Item::Function { decl, .. } => decl.is_pub,
        Item::Struct { decl, .. } => decl.is_pub,
        Item::Enum { decl, .. } => decl.is_pub,
        Item::Const { is_pub, .. }
        | Item::ExternLet { is_pub, .. }
        | Item::TypeAlias { is_pub, .. } => *is_pub,
        Item::Mod { is_public, .. } => *is_public,
        Item::Trait { .. } | Item::Static { .. } | Item::BoundAlias { .. } => true,
        Item::Impl { .. } | Item::Use { .. } | Item::Macro { .. } => false,
    };
    public.then(|| super::item_name(item)).flatten()
}

fn join(base: &[String], rest: &[String]) -> String {
    base.iter()
        .chain(rest)
        .cloned()
        .collect::<Vec<_>>()
        .join("::")
}

/// [`with_renames_resolved`] of a file whose program re-exports std items: an import of one of them is an import of the
/// std item.
pub fn with_std_names_resolved(
    file: ModuleFile<'_>,
    reexports: &StdReexports,
) -> Option<Program<'static>> {
    resolved(
        file.program,
        &StdImports {
            reexports: Some(reexports),
            package: file.package.to_vec(),
            module: file.module.to_vec(),
        },
    )
}

/// What an import path of the file being resolved can name in std.
#[derive(Default)]
pub(super) struct StdImports<'r> {
    pub(super) reexports: Option<&'r StdReexports>,
    package: Vec<String>,
    module: Vec<String>,
}

impl StdImports<'_> {
    /// The std path an import names, when the name it binds is not the std item's own or is not imported from std.
    pub(super) fn renamed(&self, name: &str, path: &str) -> Option<String> {
        if let Some((_, path)) = renamed_std_import(
            &path.split("::").map(str::to_string).collect::<Vec<_>>(),
            Some(name),
        ) {
            return Some(path);
        }
        (!path.starts_with("std::"))
            .then(|| self.reexported(path))
            .flatten()
    }

    pub(super) fn reexported(&self, path: &str) -> Option<String> {
        self.reexports?.std_path(path, &self.package, &self.module)
    }

    /// The path an import binds its name to: the std item's, when `path` is a re-export of one.
    pub(super) fn meaning(&self, path: String) -> String {
        self.reexported(&path).unwrap_or(path)
    }

    /// The names a glob import of `path` brings in, each with the std path it stands for (`None`: the program's own).
    pub(super) fn glob(&self, path: &[String]) -> Vec<(String, Option<String>)> {
        let (Some(reexports), Some((last, base))) = (self.reexports, path.split_last()) else {
            return Vec::new();
        };
        if last == "*" {
            reexports.under(&base.join("::"), &self.package, &self.module)
        } else {
            Vec::new()
        }
    }
}

/// The names a `use` binds with the path of each: `use a::{b, c}` -> `(b, a::b)`, `(c, a::c)`. A glob names none.
pub(super) fn named_imports(path: &[String], alias: Option<&str>) -> Vec<(String, String)> {
    let joined = path.join("::");
    match joined.split_once("::{") {
        Some((base, group)) => {
            let names = group
                .trim_end_matches('}')
                .split(',')
                .map(str::trim)
                .filter(|n| !n.is_empty());
            names
                .map(|n| {
                    (
                        n.rsplit("::").next().unwrap_or(n).to_string(),
                        format!("{base}::{n}"),
                    )
                })
                .collect()
        }
        None => {
            let last = joined.rsplit("::").next().unwrap_or(&joined);
            let name = alias.unwrap_or(last);
            if last == "*" {
                Vec::new()
            } else {
                vec![(name.to_string(), joined.clone())]
            }
        }
    }
}
