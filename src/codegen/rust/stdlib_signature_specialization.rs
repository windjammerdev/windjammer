//! Specialize stdlib generic method signatures from the concrete receiver type.
//!
//! `Vec::push` is registered as `push(T)` with `Owned`. At a `Vec<String>` call site the
//! formal must become `String` so IR/`string_literal_needs_owned_coercion` emit
//! `.to_string()` for string literals (and leave `&str` formals bare).

use crate::analyzer::FunctionSignature;
use crate::codegen::rust::types::parse_wj_type_name;
use crate::parser::Type;

/// Substitute stdlib type parameters (`T`, `K`, `V`, `E`) in `sig` using `receiver_ty`.
///
/// No-op when the receiver is not a known collection or has no concrete type args.
pub fn specialize_signature_for_receiver(sig: &mut FunctionSignature, receiver_ty: &Type) {
    let Some(subst) = collection_generic_subst(receiver_ty) else {
        return;
    };
    if subst.is_empty() {
        return;
    }
    for ty in sig.param_types.iter_mut() {
        *ty = substitute_type(ty, &subst);
    }
    for ty in sig.formal_param_types.iter_mut() {
        *ty = substitute_type(ty, &subst);
    }
    if let Some(ret) = sig.return_type.as_mut() {
        *ret = substitute_type(ret, &subst);
    }
}

/// Build T/K/V/E substitutions from a concrete collection type.
fn collection_generic_subst(receiver_ty: &Type) -> Option<Vec<(String, Type)>> {
    let bare = peel_ref(receiver_ty);
    match bare {
        Type::Vec(elem) => Some(vec![
            ("T".into(), elem.as_ref().clone()),
            ("E".into(), elem.as_ref().clone()),
        ]),
        Type::Parameterized(name, args) => {
            let base = name.split('<').next().unwrap_or(name.as_str());
            if crate::type_classification::is_medium_collection(base)
                || crate::type_classification::is_set_type_name(base)
            {
                let elem = args.first()?.clone();
                Some(vec![("T".into(), elem.clone()), ("E".into(), elem)])
            } else if crate::type_classification::is_map_type_name(base) {
                let key = args.first()?.clone();
                let val = args
                    .get(1)
                    .cloned()
                    .unwrap_or_else(|| Type::Custom("V".into()));
                Some(vec![
                    ("K".into(), key),
                    ("V".into(), val),
                    ("T".into(), args.first()?.clone()),
                ])
            } else {
                None
            }
        }
        // `Option<T>` / `Result<T, E>` declare the generics their methods use (`unwrap_or(default: T)`).
        Type::Option(inner) => Some(vec![("T".into(), inner.as_ref().clone())]),
        Type::Result(ok, err) => Some(vec![("T".into(), ok.as_ref().clone()), ("E".into(), err.as_ref().clone())]),
        Type::Custom(name) => {
            // `Vec<String>` may appear as a single Custom name from type_to_name.
            type_written_with_arguments(name)
                .as_ref()
                .and_then(collection_generic_subst)
        }
        _ => None,
    }
}

fn peel_ref(ty: &Type) -> &Type {
    match ty {
        Type::Reference(inner) | Type::MutableReference(inner) => peel_ref(inner),
        other => other,
    }
}

/// The type a name spells together with its arguments (`Vec<string>`), read by the parser of written types; `None` for a
/// name without arguments.
fn type_written_with_arguments(name: &str) -> Option<Type> {
    Some(parse_wj_type_name(name))
        .filter(|t| matches!(t, Type::Parameterized(_, args) if !args.is_empty()))
}

pub(super) fn substitute_type(ty: &Type, subst: &[(String, Type)]) -> Type {
    match ty {
        Type::Custom(name) => {
            if let Some((_, replacement)) = subst.iter().find(|(k, _)| k == name) {
                replacement.clone()
            } else if let Some(written) = type_written_with_arguments(name) {
                substitute_type(&written, subst)
            } else {
                ty.clone()
            }
        }
        Type::Reference(inner) => Type::Reference(Box::new(substitute_type(inner, subst))),
        Type::MutableReference(inner) => {
            Type::MutableReference(Box::new(substitute_type(inner, subst)))
        }
        Type::Vec(inner) => Type::Vec(Box::new(substitute_type(inner, subst))),
        Type::Option(inner) => Type::Option(Box::new(substitute_type(inner, subst))),
        Type::Result(ok, err) => Type::Result(
            Box::new(substitute_type(ok, subst)),
            Box::new(substitute_type(err, subst)),
        ),
        Type::Parameterized(name, args) => Type::Parameterized(
            name.clone(),
            args.iter().map(|a| substitute_type(a, subst)).collect(),
        ),
        other => other.clone(),
    }
}

/// A concrete receiver `Type` for specialization: the inferred type, or the type the name spells (`Vec<int>`). A bare
/// name is not completed from other context (the enclosing function's return type says nothing about a receiver).
pub fn receiver_type_from_name(
    receiver_type_name: Option<&str>,
    inferred: Option<&Type>,
) -> Option<Type> {
    if let Some(ty) = inferred {
        if collection_generic_subst(ty).is_some() {
            return Some(ty.clone());
        }
    }
    if let Some(name) = receiver_type_name {
        // Bare name only — insufficient for substitution.
        return Some(
            type_written_with_arguments(name).unwrap_or_else(|| Type::Custom(name.to_string())),
        );
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analyzer::OwnershipMode;
    use crate::codegen::rust::method_signature::MethodSignature;
    use crate::codegen::rust::string_utilities::string_literal_needs_owned_coercion_with_enum;

    fn vec_push_sig() -> FunctionSignature {
        MethodSignature::new(
            "Vec",
            "push",
            vec![Type::Custom("T".into())],
            vec![OwnershipMode::Owned],
            None,
            true,
        )
        .to_function_signature()
    }

    #[test]
    fn specialize_vec_string_push_makes_owned_string_formal() {
        let mut sig = vec_push_sig();
        specialize_signature_for_receiver(&mut sig, &Type::Vec(Box::new(Type::String)));
        let idx = sig.arg_param_index(0);
        assert!(
            matches!(sig.param_types.get(idx), Some(Type::String)),
            "T should become String, got {:?}",
            sig.param_types.get(idx)
        );
        assert!(
            string_literal_needs_owned_coercion_with_enum(
                Some(&sig),
                0,
                Some("push"),
                Some("Vec"),
                None,
            ),
            "specialized push must coerce string literals to owned String"
        );
    }

    #[test]
    fn specialize_hashmap_string_key_insert_value_owned() {
        let mut sig = MethodSignature::new(
            "HashMap",
            "insert",
            vec![Type::Custom("K".into()), Type::Custom("V".into())],
            vec![OwnershipMode::Owned, OwnershipMode::Owned],
            None,
            true,
        )
        .to_function_signature();
        specialize_signature_for_receiver(
            &mut sig,
            &Type::Parameterized("HashMap".into(), vec![Type::String, Type::Int]),
        );
        let key_idx = sig.arg_param_index(0);
        let val_idx = sig.arg_param_index(1);
        assert!(matches!(sig.param_types.get(key_idx), Some(Type::String)));
        assert!(matches!(sig.param_types.get(val_idx), Some(Type::Int)));
        assert!(string_literal_needs_owned_coercion_with_enum(
            Some(&sig),
            0,
            Some("insert"),
            Some("HashMap"),
            None,
        ));
    }

    #[test]
    fn unspecialized_generic_t_does_not_force_to_string() {
        let sig = vec_push_sig();
        // Without specialization, Custom("T") must not look like owned String —
        // this documents the pre-fix failure mode that finalize stripped .to_string().
        assert!(
            !crate::codegen::rust::string_utilities::param_is_owned_string_type(
                sig.param_types.get(sig.arg_param_index(0)).unwrap()
            )
        );
    }

}
