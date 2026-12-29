//! The traits of Rust's std (and serde) in generated code: which of them a written name means, how it is spelled there and
//! which `use` it takes. The resolver answers the first (`resolve::TraitNames`): a program's own `trait Display` is a trait
//! like any other, so nothing here or in the callers looks at the name.

use super::CodeGenerator;
use crate::analyzer::AnalyzedFunction;
use crate::inference::InferredBounds;
use crate::parser::{DerivableTrait, Item, Program};
use crate::resolve::{imported_builtin_traits, PackageTraitNames, TraitNames};
use crate::stdlib_surface::std_types::StdType;
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

/// What the generator knows about the trait names of the file it writes, and about the type names in it (`std_type_names.rs`).
#[derive(Default)]
pub(crate) struct TraitScope {
    package: Arc<PackageTraitNames>,
    names: Arc<TraitNames>,
    /// The inline module being written.
    module: Vec<String>,
    /// The built-in traits the file imports itself.
    imported: BTreeSet<DerivableTrait>,
    /// The built-in traits the generated file names without a path.
    pub(super) used: BTreeSet<DerivableTrait>,
}

impl TraitScope {
    fn enter_file(&mut self, program: &Program<'_>) {
        self.read_names_of(program);
        self.imported = imported_builtin_traits(&program.items);
        self.used.clear();
    }

    /// From here on, names mean what they mean in the file of `program`.
    pub(super) fn read_names_of(&mut self, program: &Program<'_>) {
        self.names = self.package.of(program);
        self.module.clear();
    }

    /// The trait names of the inline module `module` from here on; returns the module they were read in before.
    pub(super) fn enter_module(&mut self, module: Vec<String>) -> Vec<String> {
        std::mem::replace(&mut self.module, module)
    }

    pub(super) fn module(&self) -> &[String] {
        &self.module
    }

    pub(super) fn is_taken(&self, trait_: DerivableTrait) -> bool {
        self.names.is_taken(trait_)
    }

    pub(super) fn std_type(&self, written: &str) -> Option<StdType> {
        self.names.types().std_type(&self.module, written)
    }

    /// Does the module being written import the std type `t` under its own name?
    pub(super) fn imports_type(&self, t: StdType) -> bool {
        self.names.types().imports(&self.module, t)
    }

    /// Can an inferred type called `name` be one that another module declares, though the name does not mean it here?
    pub(super) fn type_is_declared_elsewhere(&self, name: &str) -> bool {
        self.names.types().is_declared_elsewhere(&self.module, name)
    }

    pub(super) fn builtin(&self, written: &str) -> Option<DerivableTrait> {
        self.names.builtin(&self.module, written)
    }
}

/// `Into<string>` without the path it is written with, and the rest: (`Into`, `<string>`).
fn split_arguments(bound: &str) -> (&str, &str) {
    bound.split_at(bound.find('<').unwrap_or(bound.len()))
}

impl<'ast> CodeGenerator<'ast> {
    /// What the trait names of the build's files mean; a file on its own needs none.
    pub(crate) fn set_package_trait_names(&mut self, names: Arc<PackageTraitNames>) {
        self.idiom.traits.package = names;
    }

    pub(super) fn enter_file_traits(&mut self, program: &Program<'_>) {
        self.idiom.traits.enter_file(program);
    }

    /// `(type, trait)` of every hand-written impl of a built-in trait among `items`, the items of the file last entered.
    pub(super) fn note_builtin_impls(&mut self, items: &[Item<'_>]) {
        for item in items {
            if let Item::Impl { block, .. } = item {
                if let Some(trait_) = block
                    .trait_name
                    .as_deref()
                    .and_then(|t| self.idiom.traits.builtin(t))
                {
                    self.idiom
                        .user_trait_impls
                        .insert((block.type_name.clone(), trait_));
                }
            }
        }
    }

    /// The trait of Rust's std that the trait name `written` means where code is being written.
    pub(super) fn builtin_trait(&self, written: &str) -> Option<DerivableTrait> {
        self.idiom.traits.builtin(written)
    }

    /// The built-in trait the current `impl` block implements.
    pub(super) fn implemented_builtin(&self) -> Option<DerivableTrait> {
        self.builtin_trait(self.current_trait_impl_name.as_deref()?)
    }

    /// The analyzed methods of the trait the current `impl` block implements (keyed as the analyzer keys them: a trait of
    /// Rust's std by its path).
    pub(super) fn implemented_trait_methods(
        &self,
    ) -> Option<&HashMap<String, AnalyzedFunction<'ast>>> {
        let written = self.current_trait_impl_name.as_deref()?;
        if let Some(trait_) = self.builtin_trait(written) {
            return self.analyzed_trait_methods.get(trait_.rust_path());
        }
        let leaf = crate::type_classification::type_name_leaf(written);
        self.analyzed_trait_methods
            .get(written)
            .or_else(|| self.analyzed_trait_methods.get(leaf))
    }

    /// The trait `written`, arguments left out, as the generated file has to spell it.
    pub(super) fn trait_to_rust(&self, written: &str) -> String {
        let scope = &self.idiom.traits;
        self.spell_std_item(
            scope
                .names
                .path_beside_own(&scope.module, written)
                .unwrap_or(written),
        )
    }

    /// Rust's `trait_` for a bound that the program did not write: by its path where the name is the program's.
    pub(super) fn std_bound(&self, trait_: DerivableTrait) -> &'static str {
        if self.idiom.traits.is_taken(trait_) {
            trait_.rust_path()
        } else {
            trait_.name()
        }
    }

    /// The bounds the body of a function asks for, `written` giving those the program wrote on a type parameter. They name
    /// traits of Rust's std, whatever the program calls its own; a call `x.hash()` asks for none of them where a trait of
    /// the program that `x` is bound to declares `hash`.
    pub(super) fn inferred_bounds_to_rust<'p>(
        &self,
        inferred: &InferredBounds,
        written: impl Fn(&str) -> Vec<&'p String>,
    ) -> InferredBounds {
        inferred
            .without_declared_methods(|param, method| {
                written(param)
                    .iter()
                    .any(|bound| self.own_trait_declares(split_arguments(bound).0, method))
            })
            .map_traits(|bound| self.inferred_bound(bound))
    }

    fn own_trait_declares(&self, written: &str, method: &str) -> bool {
        let leaf = crate::type_classification::type_name_leaf(written);
        self.builtin_trait(written).is_none()
            && self
                .analyzed_trait_methods
                .get(leaf)
                .is_some_and(|methods| methods.contains_key(method))
    }

    fn inferred_bound(&self, bound: &str) -> String {
        let (name, arguments) = split_arguments(bound);
        match DerivableTrait::from_name(name) {
            Some(trait_) => format!("{}{arguments}", self.std_bound(trait_)),
            None => bound.to_string(),
        }
    }

    /// `#[derive(..)]` of the listed traits. The derives of serde are imported under the traits' names, so the program's own
    /// trait of that name takes a path here too.
    pub(super) fn derive_attribute(&self, traits: &[String]) -> String {
        let imported = [DerivableTrait::Serialize, DerivableTrait::Deserialize];
        let spelled: Vec<&str> = traits
            .iter()
            .map(|t| {
                imported
                    .iter()
                    .find(|i| i.name() == t)
                    .map_or(t.as_str(), |i| self.std_bound(*i))
            })
            .collect();
        format!("#[derive({})]\n", spelled.join(", "))
    }

    /// `use serde::{Serialize, Deserialize};`, without a name the program declares itself.
    pub(super) fn serde_import(&self) -> String {
        let names: Vec<&str> = [DerivableTrait::Serialize, DerivableTrait::Deserialize]
            .iter()
            .filter(|t| !self.idiom.traits.is_taken(**t))
            .map(|t| t.name())
            .collect();
        match names.as_slice() {
            [] => String::new(),
            [one] => format!("use serde::{one};\n"),
            _ => format!("use serde::{{{}}};\n", names.join(", ")),
        }
    }

    /// The `use` of the trait `write!` calls; it needs no name, and the program may have taken `Write`.
    pub(super) fn fmt_write_import(&self) -> &'static str {
        if self.idiom.traits.is_taken(DerivableTrait::Write) {
            "use std::fmt::Write as _;\n"
        } else {
            "use std::fmt::Write;\n"
        }
    }

    /// The generated file names the trait `written`: note the `use` it needs, if it needs one.
    pub(super) fn note_trait_use(&mut self, written: &str) {
        let name = split_arguments(written).0;
        if let Some(trait_) = self
            .builtin_trait(name)
            .filter(|t| t.name() == name && !self.idiom.traits.is_taken(*t))
        {
            self.idiom.traits.used.insert(trait_);
        }
    }

    /// The `use` lines of the traits noted, but for those that Rust's prelude has and those the file imports itself.
    pub(super) fn trait_imports(&self) -> String {
        let scope = &self.idiom.traits;
        let mut paths: Vec<&str> = scope
            .used
            .difference(&scope.imported)
            .filter(|t| t.needs_import())
            .map(|t| t.rust_path())
            .collect();
        paths.sort_by_key(|p| p.rsplit("::").next());
        paths.iter().map(|p| format!("use {p};\n")).collect()
    }
}
