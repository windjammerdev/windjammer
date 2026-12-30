//! Which trait a written name means where Rust has one of that name too. `impl Display for Tag` is about std's `Display` in
//! one module and about the program's own `trait Display` in the next: the declarations and imports in scope decide. The
//! answer is a [`DerivableTrait`] or "not one of those"; nothing after this step compares the name.

use super::collect::Collected;
use super::def::DefId;
use super::lookup::{Found, Guard, Ns, EXTERN_ROOTS};
use super::type_names::{self, TypeNames};
use super::uses::{expand_use, Binding, UseDecl};
use super::{collect_scopes, ParsedFile};
use crate::parser::ast::core::{FunctionDecl, Item, Program};
use crate::parser::ast::types::TypeParam;
use crate::parser::ast::DerivableTrait;
use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// A built-in trait, and the path a name that means it stands for (`std::fmt::Write`, `std::io::Write`).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Builtin {
    trait_: DerivableTrait,
    path: String,
}

/// Name as written -> what it means; `None` for a trait of the program or of another package.
type Meanings = BTreeMap<String, Option<Builtin>>;

/// What the trait names written in one file mean.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct TraitNames {
    /// Inline module path (empty for the file itself) -> the names that need more than their spelling to be understood.
    modules: BTreeMap<Vec<String>, Meanings>,
    /// The built-in traits whose name the package declares as a type or trait of its own, in any module.
    taken: Arc<BTreeSet<DerivableTrait>>,
    types: TypeNames,
}

/// A bound or trait name without its arguments: `Into<string>` is `Into`, `Fn(int) -> int` is `Fn`.
fn without_arguments(written: &str) -> &str {
    written.split(['<', '(']).next().unwrap_or(written).trim()
}

/// The built-in trait a full path names, from the crate that declares it or, for one of std, from `core` or `alloc`.
fn of_rust_path<S: AsRef<str>>(path: &[S]) -> Option<DerivableTrait> {
    let (root, rest) = path.split_first()?;
    let trait_ = DerivableTrait::from_name(rest.last()?.as_ref())?;
    let home = trait_.rust_path().split("::").next()?;
    let root = root.as_ref();
    (root == home || EXTERN_ROOTS.contains(&root) && EXTERN_ROOTS.contains(&home)).then_some(trait_)
}

impl TraitNames {
    /// The built-in trait `written` means in the inline module `module` of the file; `None` for any other trait.
    pub fn builtin(&self, module: &[String], written: &str) -> Option<DerivableTrait> {
        let name = without_arguments(written);
        if let Some(meaning) = self.modules.get(module).and_then(|names| names.get(name)) {
            return meaning.as_ref().map(|b| b.trait_);
        }
        match name.split("::").collect::<Vec<_>>().as_slice() {
            [bare] => DerivableTrait::from_name(bare),
            path => of_rust_path(path),
        }
    }

    /// What the type names of the file mean.
    pub fn types(&self) -> &TypeNames {
        &self.types
    }

    /// How generated Rust has to spell `written` when the package declares something of that name too: a glob import of
    /// the declaring module (`use super::*`) would hide the prelude's trait, and a `use` would clash with the declaration.
    pub fn path_beside_own(&self, module: &[String], written: &str) -> Option<&str> {
        let meaning = self.modules.get(module)?.get(without_arguments(written))?;
        let builtin = meaning
            .as_ref()
            .filter(|b| self.taken.contains(&b.trait_))?;
        Some(&builtin.path)
    }

    /// Does the package declare a type or trait that has the name of the built-in `trait_`?
    pub fn is_taken(&self, trait_: DerivableTrait) -> bool {
        self.taken.contains(&trait_)
    }
}

/// [`TraitNames`] (and the [`TypeNames`] with them) of every file of a package, by source file.
#[derive(Debug, Default)]
pub struct PackageTraitNames {
    files: HashMap<PathBuf, Arc<TraitNames>>,
}

/// `visit(path, items)` for a file's own items (the empty path) and those of each of its inline modules.
pub(super) fn each_module<'p, 'a>(
    items: &'p [Item<'a>],
    path: &mut Vec<String>,
    visit: &mut impl FnMut(&[String], &'p [Item<'a>]),
) {
    visit(path, items);
    for item in items {
        if let Item::Mod { name, items, .. } = item {
            path.push(name.clone());
            each_module(items, path, visit);
            path.pop();
        }
    }
}

/// Every trait name written in the items of one module: implemented, derived from, or asked for in a bound.
fn written_names<'p>(items: &'p [Item<'_>]) -> BTreeSet<&'p str> {
    fn params<'p>(
        type_params: &'p [TypeParam],
        where_clause: &'p [(String, Vec<String>)],
        out: &mut BTreeSet<&'p str>,
    ) {
        let bounds = type_params
            .iter()
            .flat_map(|p| &p.bounds)
            .chain(where_clause.iter().flat_map(|(_, b)| b));
        out.extend(bounds.map(|b| without_arguments(b)));
    }
    fn function<'p>(f: &'p FunctionDecl<'_>, out: &mut BTreeSet<&'p str>) {
        params(&f.type_params, &f.where_clause, out);
    }
    let mut out = BTreeSet::new();
    for item in items {
        match item {
            Item::Function { decl, .. } => function(decl, &mut out),
            Item::Struct { decl, .. } => params(&decl.type_params, &decl.where_clause, &mut out),
            Item::Enum { decl, .. } => params(&decl.type_params, &[], &mut out),
            Item::Trait { decl, .. } => {
                out.extend(decl.supertraits.iter().map(|s| without_arguments(s)));
                for method in &decl.methods {
                    params(&method.type_params, &[], &mut out);
                }
            }
            Item::Impl { block, .. } => {
                out.extend(block.trait_name.as_deref().map(without_arguments));
                params(&block.type_params, &block.where_clause, &mut out);
                block.functions.iter().for_each(|f| function(f, &mut out));
            }
            _ => {}
        }
    }
    out
}

pub(super) fn uses<'p, 'a>(items: &'p [Item<'a>]) -> impl Iterator<Item = UseDecl> + use<'p, 'a> {
    items.iter().flat_map(|item| match item {
        Item::Use { path, alias, .. } => expand_use(path, alias, false, &None),
        _ => Vec::new(),
    })
}

/// The built-in traits a module imports under their own name (`use std::fmt::Display`).
pub fn imported_builtin_traits(items: &[Item<'_>]) -> BTreeSet<DerivableTrait> {
    uses(items)
        .filter_map(|u| {
            of_rust_path(&u.segments).filter(|t| u.binding == Binding::Named(t.name().to_string()))
        })
        .collect()
}

/// Does what `name` means in this module take more than its spelling to tell: it is a path, an import binds it to
/// something else, or the package declares something of that name?
fn needs_scope(name: &str, items: &[Item<'_>], taken: &BTreeSet<DerivableTrait>) -> bool {
    if name.contains("::") {
        return true;
    }
    let builtin = DerivableTrait::from_name(name);
    builtin.is_some_and(|t| taken.contains(&t))
        || uses(items).any(|u| {
            u.binding == Binding::Named(name.to_string()) && of_rust_path(&u.segments) != builtin
        })
}

impl PackageTraitNames {
    /// `files` are all files of one build. Their scopes are collected only when a name in them needs it: a package that
    /// declares and renames no such trait costs one walk over its items.
    pub fn new(files: &[ParsedFile<'_>]) -> Self {
        Self::beside_std(files, |_| false)
    }

    /// [`Self::new`] of a build that has files of std among its own: what those declare is std's.
    pub fn beside_std(files: &[ParsedFile<'_>], of_std: impl Fn(&Path) -> bool) -> Self {
        let (mut taken, mut taken_types) = (BTreeSet::new(), BTreeSet::new());
        for file in files {
            each_module(&file.program.items, &mut Vec::new(), &mut |_, items| {
                taken_types
                    .extend(type_names::declared_names(items).filter(|_| !of_std(&file.file)));
                taken.extend(items.iter().filter_map(|i| match i {
                    Item::Trait { decl, .. } => DerivableTrait::from_name(&decl.name),
                    Item::Struct { decl, .. } => DerivableTrait::from_name(&decl.name),
                    Item::Enum { decl, .. } => DerivableTrait::from_name(&decl.name),
                    Item::TypeAlias { name, .. } => DerivableTrait::from_name(name),
                    _ => None,
                }));
            });
        }
        let taken = Arc::new(taken);
        let scopes = OnceCell::new();
        let mut out = PackageTraitNames::default();
        for file in files {
            let types = type_names::of_file(file, &taken_types, || {
                scopes.get_or_init(|| collect_scopes(files))
            });
            let mut names = TraitNames {
                modules: BTreeMap::new(),
                taken: taken.clone(),
                types,
            };
            each_module(&file.program.items, &mut Vec::new(), &mut |path, items| {
                let asked: Vec<&str> = written_names(items)
                    .into_iter()
                    .filter(|n| needs_scope(n, items, &taken))
                    .collect();
                if asked.is_empty() {
                    return;
                }
                let scopes = scopes.get_or_init(|| collect_scopes(files));
                let Some(module) = scopes.module_at(&[file.module_path.as_slice(), path].concat())
                else {
                    return;
                };
                let meanings = asked
                    .iter()
                    .map(|n| (n.to_string(), scopes.trait_meaning(module, n)))
                    .collect();
                names.modules.insert(path.to_vec(), meanings);
            });
            if let Some(source) = file.program.source_file() {
                out.files.insert(source, Arc::new(names));
            }
        }
        out
    }

    /// The names of the file `program` was parsed from. A file this package does not know is read on its own: what it
    /// declares and imports by name is known, what a glob brings in from another file is not.
    pub fn of(&self, program: &Program<'_>) -> Arc<TraitNames> {
        let file = program.source_file().unwrap_or_default();
        if let Some(names) = self.files.get(&file) {
            return names.clone();
        }
        let alone = PackageTraitNames::new(&[ParsedFile::new(Vec::new(), file.clone(), program)]);
        alone.files.get(&file).cloned().unwrap_or_default()
    }
}

impl Collected<'_> {
    /// Does the trait name `written` in `module` mean a trait of Rust's std (or serde), not one of the program?
    pub fn is_builtin_trait(&self, module: DefId, written: &str) -> bool {
        self.trait_meaning(module, written).is_some()
    }

    /// What the trait name `written` means in `module`.
    fn trait_meaning(&self, module: DefId, written: &str) -> Option<Builtin> {
        let written = without_arguments(written);
        let segments: Vec<String> = written.split("::").map(str::to_string).collect();
        // the module's own scope: a trait of the root is not in scope in its child modules, and neither is one that only the
        // implicit re-export rule would find
        let mut guard = Guard::explicit_only();
        let found = match segments.as_slice() {
            [bare] => self.lookup_in_module(module, bare, Ns::Type, &mut guard),
            _ => self.resolve_use_path(module, &segments, Ns::Type, &mut guard),
        };
        let prelude = || {
            let trait_ = DerivableTrait::from_name(written)?;
            Some(Builtin {
                trait_,
                path: trait_.rust_path().to_string(),
            })
        };
        match found.first() {
            None => prelude(),
            Some(Found::Def(_)) => None,
            Some(Found::External(path)) => match of_rust_path(path) {
                Some(trait_) => Some(Builtin {
                    trait_,
                    path: path.join("::"),
                }),
                // a glob of another package may or may not bring the name in; the package did not say so
                None if segments.len() == 1 && !self.imports_by_name(module, written) => prelude(),
                None => None,
            },
        }
    }
}

#[cfg(test)]
#[path = "trait_names_tests.rs"]
mod tests;
