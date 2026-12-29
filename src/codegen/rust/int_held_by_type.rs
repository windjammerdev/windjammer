//! Does a type hold a WJ `int`? The declarations it is made of answer: the fields of a struct, the target of a `type`
//! alias, the payloads of an enum, the value slot a std file declares for a runtime type. An untyped number next to such
//! a value stays an `int`. A type whose declaration this file cannot see is not guessed about: the answer is "unknown".

use super::CodeGenerator;
use crate::parser::Type;
use std::borrow::Cow;
use std::collections::HashSet;

/// `Grid` of `Grid<T>`.
fn base_name(name: &str) -> &str {
    name.split('<').next().unwrap_or(name)
}

/// One part that holds an `int` answers for the whole; else one unknown part leaves the whole unknown.
fn any_part(answers: impl Iterator<Item = Option<bool>>) -> Option<bool> {
    let mut whole = Some(false);
    for part in answers {
        match part {
            Some(true) => return part,
            None => whole = None,
            Some(false) => {}
        }
    }
    whole
}

impl<'ast> CodeGenerator<'ast> {
    /// `Some(true)` when `t` is a WJ `int` or holds one, `Some(false)` when every part of it is declared and none does,
    /// `None` when a part is declared nowhere this file can see.
    pub(super) fn type_holds_wj_int(&self, t: &Type) -> Option<bool> {
        self.holds_wj_int(t, &mut HashSet::new())
    }

    /// `t` without the wrappers a value passes through (`&T`, `&mut T`, `Option<T>`, `Result<T, E>`), and with `Self`
    /// read as the type of the impl being generated.
    pub(super) fn returned_value_type<'t>(&self, t: &'t Type) -> Cow<'t, Type> {
        match Self::peel_option_result_payload(t) {
            Type::Reference(inner) | Type::MutableReference(inner) => {
                self.returned_value_type(inner)
            }
            Type::Custom(name) if name == "Self" => match &self.current_struct_name {
                Some(this) => Cow::Owned(Type::Custom(base_name(this).to_string())),
                None => Cow::Borrowed(t),
            },
            value => Cow::Borrowed(value),
        }
    }

    fn holds_wj_int(&self, t: &Type, seen: &mut HashSet<String>) -> Option<bool> {
        match &*self.returned_value_type(t) {
            Type::Int => Some(true),
            Type::Int32 | Type::Uint | Type::Float | Type::Bool | Type::String => Some(false),
            Type::Tuple(parts) => any_part(parts.iter().map(|p| self.holds_wj_int(p, seen))),
            Type::Vec(inner) | Type::Array(inner, _) => self.holds_wj_int(inner, seen),
            // `Held<int>`: what it is given answers, then what it declares (its own type parameters name nothing here).
            // Of a type declared out of sight only the arguments are known, and they are not all it may hold.
            Type::Parameterized(name, args) => {
                let given = any_part(args.iter().map(|a| self.holds_wj_int(a, seen)));
                if given == Some(true) || self.declaration_holds_wj_int(name, seen) == Some(true) {
                    return Some(true);
                }
                given.filter(|_| self.type_is_declared(name))
            }
            Type::Custom(name) if matches!(name.as_str(), "int" | "i64") => Some(true),
            Type::Custom(name)
                if crate::type_classification::is_primitive_type_name(name)
                    || matches!(name.as_str(), "uint" | "float" | "string") =>
            {
                Some(false)
            }
            Type::Custom(name) => self.declaration_holds_wj_int(name, seen),
            _ => None,
        }
    }

    fn declaration_holds_wj_int(&self, name: &str, seen: &mut HashSet<String>) -> Option<bool> {
        if !seen.is_empty() {
            return self.visit_declaration(name, seen);
        }
        // asked for every number of a function that returns the type: the declarations of a file do not change under it
        if let Some(known) = self.idiom.types_holding_int.borrow().get(name) {
            return *known;
        }
        let answer = self.visit_declaration(name, seen);
        self.idiom
            .types_holding_int
            .borrow_mut()
            .insert(name.to_string(), answer);
        answer
    }

    /// This file sees what `name` declares: an alias, a struct or an enum of the program, or a std
    /// container, which holds what it is given.
    fn type_is_declared(&self, name: &str) -> bool {
        self.idiom.file_type_aliases.contains_key(name)
            || self.lookup_struct_field_types(name).is_some()
            || self.enum_variant_types.payloads_of(name).is_some()
            || crate::type_classification::is_stdlib_collection_or_wrapper(&Type::Custom(
                name.to_string(),
            ))
    }

    fn visit_declaration(&self, name: &str, seen: &mut HashSet<String>) -> Option<bool> {
        if !seen.insert(name.to_string()) {
            return Some(false); // a recursive type: the first visit answers
        }
        if let Some(target) = self.idiom.file_type_aliases.get(name) {
            return self.holds_wj_int(target, seen);
        }
        if let Some(fields) = self.lookup_struct_field_types(name) {
            return any_part(fields.values().map(|f| self.holds_wj_int(f, seen)));
        }
        if let Some(payloads) = self.enum_variant_types.payloads_of(name) {
            return any_part(payloads.map(|p| self.holds_wj_int(p, seen)));
        }
        super::type_casting::assignment_int_peer_from_owner_type_name(
            name,
            &self.user_declared_struct_names,
        )
        .and_then(|slot| self.holds_wj_int(&slot, seen))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analyzer::SignatureRegistry;
    use crate::CompilationTarget;

    fn named(name: &str) -> Type {
        Type::Custom(name.to_string())
    }

    fn of(name: &str, args: &[Type]) -> Type {
        Type::Parameterized(name.to_string(), args.to_vec())
    }

    /// What a type declared out of sight holds is not known, whatever it is given; what a std container is given is all.
    #[test]
    fn a_generic_type_out_of_sight_is_unknown() {
        let mut g = CodeGenerator::new(SignatureRegistry::empty(), CompilationTarget::Rust);
        let enums = [("Slot::Full", vec![Type::String]), ("Slot::Free", vec![])];
        let enums = enums.map(|(key, payload)| (key.to_string(), payload));
        g.enum_variant_types.extend(enums);
        assert_eq!(g.type_holds_wj_int(&of("Elsewhere", &[Type::String])), None);
        assert_eq!(
            g.type_holds_wj_int(&of("Elsewhere", &[Type::Int])),
            Some(true)
        );
        assert_eq!(
            g.type_holds_wj_int(&of("HashSet", &[Type::String])),
            Some(false)
        );
        assert_eq!(
            g.type_holds_wj_int(&of("Slot", &[Type::String])),
            Some(false)
        );
        let map = |value: Type| of("HashMap", &[Type::String, value]);
        assert_eq!(
            g.type_holds_wj_int(&map(of("Elsewhere", &[Type::Bool]))),
            None
        );
        assert_eq!(g.type_holds_wj_int(&map(Type::Int)), Some(true));
    }

    /// `Self` is the type of the impl being generated, behind a reference and in an `Option` too.
    #[test]
    fn self_is_the_type_of_the_impl() {
        let mut g = CodeGenerator::new(SignatureRegistry::empty(), CompilationTarget::Rust);
        let in_option = Type::Option(Box::new(Type::Reference(Box::new(named("Self")))));
        assert_eq!(*g.returned_value_type(&in_option), named("Self"));
        g.current_struct_name = Some("Grid<T>".to_string());
        assert_eq!(*g.returned_value_type(&in_option), named("Grid"));
        assert_eq!(*g.returned_value_type(&Type::Int), Type::Int);
    }
}
