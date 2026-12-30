//! The types of std in generated code: which of them a written name means, and how the file spells it. The resolver
//! answers the first (`resolve::TypeNames`): a program's own `struct Map` is a type like any other, so nothing here or in
//! the callers looks at the name.

use super::types::{type_to_rust_mapped, with_lifetime, TypeSpelling};
use super::CodeGenerator;
use crate::parser::Type;
use crate::stdlib_surface::std_types::StdType;

impl CodeGenerator<'_> {
    /// The type of std that the type name `written` means where code is being written.
    pub(super) fn std_type(&self, written: &str) -> Option<StdType> {
        self.idiom.traits.std_type(written)
    }

    /// Does `written` have the name of a std type and mean another one, the program's or another package's?
    pub(super) fn is_own_beside_std(&self, written: &str) -> bool {
        let leaf = crate::type_classification::type_name_leaf(written);
        StdType::from_name(leaf).is_some() && self.std_type(written).is_none()
    }

    /// Does the name of the std type `t` mean it where code is being written?
    pub(super) fn is_stds(&self, t: StdType) -> bool {
        self.std_type(t.name()) == Some(t)
    }

    /// [`Self::is_own_beside_std`] of the type `ty`, behind references too. The parser writes `Vec<T>`, `Option<T>` and
    /// `Result<T, E>` as types of their own, whoever declares them.
    pub(super) fn is_own_type_beside_std(&self, ty: &Type) -> bool {
        match ty {
            Type::Reference(inner) | Type::MutableReference(inner) => {
                self.is_own_type_beside_std(inner)
            }
            Type::Custom(name) | Type::Parameterized(name, _) => self.is_own_beside_std(name),
            Type::Vec(_) => !self.is_stds(StdType::Vec),
            Type::Option(_) => !self.is_stds(StdType::Option),
            Type::Result(..) => !self.is_stds(StdType::Result),
            _ => false,
        }
    }

    /// The type name `written`, arguments left out, as the generated file has to spell it. A std type that wraps one of
    /// Rust (`Map` of `HashMap`) has the program's name for it where the file imports it by that name, and Rust's name
    /// elsewhere; any other name keeps its spelling.
    pub(super) fn type_name_to_rust(&self, written: &str) -> String {
        if let Some(name) = self.std_item_name(written) {
            return name;
        }
        let wrapped = self.std_type(written).and_then(|t| Some((t, t.wraps()?)));
        match wrapped {
            Some((t, _)) if self.idiom.traits.imports_type(t) => t.name().to_string(),
            Some((_, rust)) if self.imports_itself(rust) => StdType::HashMap.name().to_string(),
            Some((_, rust)) => rust.to_string(),
            None => self.qualified_type_name(&written.replace('.', "::")),
        }
    }

    /// Does the generated file get a `use` for the Rust type `rust` as soon as the name stands in it? `HashMap` does, where
    /// the program means nothing else by that name and no import gives the type another one (`use std::map::Map`).
    fn imports_itself(&self, rust: &str) -> bool {
        let traits = &self.idiom.traits;
        let renames = |t: &StdType| t.wraps() == Some(rust) && traits.imports_type(*t);
        StdType::from_path(rust) == Some(StdType::HashMap)
            && self.is_stds(StdType::HashMap)
            && traits.module().is_empty()
            && !StdType::ALL.iter().any(renames)
    }

    /// A path into an external module goes through the module that the file knows (`extern_submodule_qualifiers`).
    fn qualified_type_name(&self, path: &str) -> String {
        let parents = &self.extern_submodule_qualifiers;
        if parents.is_empty() {
            path.to_string()
        } else {
            super::codegen_helpers::qualify_parent_child_external_path(parents, path)
        }
    }

    fn with_type_spelling<R>(&self, write: impl FnOnce(TypeSpelling<'_>) -> R) -> R {
        write(TypeSpelling {
            name: &|name| self.type_name_to_rust(name),
            std_type: &|name| self.std_type(name),
        })
    }

    pub(crate) fn type_to_rust(&self, type_: &Type) -> String {
        self.with_type_spelling(|spelling| type_to_rust_mapped(type_, spelling))
    }

    /// [`Self::type_to_rust`] with the lifetime `'a` on every reference.
    pub(super) fn type_to_rust_with_lifetime(&self, type_: &Type) -> String {
        self.with_type_spelling(|spelling| with_lifetime(type_, spelling))
    }
}
