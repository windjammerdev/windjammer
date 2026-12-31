//! Does a type hold a WJ `int`? The declarations it is made of answer: the fields of a struct, the target of a `type`
//! alias, the payloads of an enum, the value slot a std file declares for a runtime type. An untyped number next to such
//! a value stays an `int`. A type whose declaration this file cannot see is not guessed about: the answer is "unknown".

use super::CodeGenerator;
use crate::parser::Type;
use std::collections::HashSet;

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

    fn holds_wj_int(&self, t: &Type, seen: &mut HashSet<String>) -> Option<bool> {
        match Self::peel_option_result_payload(t) {
            Type::Int => Some(true),
            Type::Int32 | Type::Uint | Type::Float | Type::Bool | Type::String => Some(false),
            Type::Tuple(parts) => any_part(parts.iter().map(|p| self.holds_wj_int(p, seen))),
            Type::Vec(inner) | Type::Array(inner, _) => self.holds_wj_int(inner, seen),
            // `Held<int>`: what it is given answers, then what it declares (its own type parameters name nothing here)
            Type::Parameterized(name, args) => {
                let given = any_part(args.iter().map(|a| self.holds_wj_int(a, seen)));
                match given {
                    Some(true) => given,
                    _ if self.declaration_holds_wj_int(name, seen) == Some(true) => Some(true),
                    _ => given,
                }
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
        let variants = format!("{name}::");
        let mut payloads = self
            .enum_variant_types
            .iter()
            .filter(|(key, _)| key.starts_with(&variants))
            .peekable();
        if payloads.peek().is_some() {
            return any_part(
                payloads
                    .flat_map(|(_, payload)| payload)
                    .map(|p| self.holds_wj_int(p, seen)),
            );
        }
        super::type_casting::assignment_int_peer_from_owner_type_name(
            name,
            &self.user_declared_struct_names,
        )
        .and_then(|slot| self.holds_wj_int(&slot, seen))
    }
}
