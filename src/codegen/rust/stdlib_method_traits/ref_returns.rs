use super::arg_borrowing::method_is_map_key_qualified;
use super::helpers::{lookup_sig, return_type_is};
use super::runtime_borrow::is_collection_key_lookup;
use super::std_imports::is_map_type_name;
use crate::analyzer::{FunctionSignature, SignatureRegistry};
use crate::parser::Type;

/// Return type is `Option<&T>` / `Option<Reference(_)>`.
pub fn method_returns_option_shared_ref(sig: &FunctionSignature) -> bool {
    return_type_is(sig, |ty| {
        matches!(
            ty,
            Type::Option(inner) if matches!(inner.as_ref(), Type::Reference(_))
        )
    })
}

/// Return type is `Option<&mut T>` / `Option<MutableReference(_)>`.
pub fn method_returns_option_mut_ref(sig: &FunctionSignature) -> bool {
    return_type_is(sig, |ty| {
        matches!(
            ty,
            Type::Option(inner) if matches!(inner.as_ref(), Type::MutableReference(_))
        )
    })
}

/// Parsed return type is `Option<&T>`.
pub fn type_is_option_shared_ref(ty: &Type) -> bool {
    matches!(
        ty,
        Type::Option(inner) if matches!(inner.as_ref(), Type::Reference(_))
    )
}

/// Parsed return type is `Option<&mut T>`.
pub fn type_is_option_mut_ref(ty: &Type) -> bool {
    matches!(
        ty,
        Type::Option(inner) if matches!(inner.as_ref(), Type::MutableReference(_))
    )
}

/// Map/set key lookup returning a shared reference inside `Option` (e.g. `HashMap::get`).
///
/// WJ `std::map::Map::get -> Option<V>` (often with owned `key: K`) is surface sugar; the
/// Rust backend lowers to `HashMap::get -> Option<&V>`. Project analysis of `std/map.wj`
/// must not hide that shared-ref contract (P3.638 / event `get_data_string`).
pub fn is_map_shared_get_call(
    method: &str,
    receiver_type: Option<&str>,
    registry: &SignatureRegistry,
) -> bool {
    let sig = lookup_sig(method, receiver_type, registry);
    let Some(sig) = sig else {
        return false;
    };
    let receiver_is_map = receiver_type.is_some_and(|rt| {
        let base = rt.split('<').next().unwrap_or(rt);
        is_map_type_name(base)
    });
    // Project registries often shadow `Map::get -> Option<V>` and omit `HashMap::get`.
    // The Rust backend contract lives on the stdlib baseline (`Option<&V>`), not the
    // caller's registry (P3.638 / event `get_data_string`).
    let stdlib = SignatureRegistry::stdlib();
    let backend_shared_get = ["HashMap", "BTreeMap"].iter().any(|backend| {
        let key = format!("{backend}::{method}");
        registry
            .get_signature(&key)
            .or_else(|| stdlib.get_signature(&key))
            .is_some_and(method_returns_option_shared_ref)
    });
    let returns_shared =
        method_returns_option_shared_ref(sig) || (receiver_is_map && backend_shared_get);
    if !returns_shared {
        return false;
    }
    if method_is_map_key_qualified(method, receiver_type, registry) {
        return true;
    }
    if is_collection_key_lookup(sig, 0, receiver_type) {
        return true;
    }
    // WJ Map::get may record Owned keys; still a shared-ref get via HashMap contract.
    receiver_is_map && backend_shared_get
}

/// Name of a method on `receiver_type` that returns `Option<&mut T>`, if any.
/// Prefers the conventional Rust map API name when present; otherwise any match.
pub fn map_option_mut_ref_method_name<'a>(
    receiver_type: Option<&str>,
    registry: &'a SignatureRegistry,
) -> Option<&'a str> {
    let rt = receiver_type?;
    let preferred = format!("{rt}::get_mut");
    if let Some(sig) = registry.get_signature(&preferred) {
        if method_returns_option_mut_ref(sig) {
            return Some("get_mut");
        }
    }
    let prefix = format!("{rt}::");
    for (key, sig) in registry.signatures_for_receiver_prefix(&prefix) {
        if method_returns_option_mut_ref(sig) {
            return key.rsplit("::").next();
        }
    }
    None
}

/// Whether the receiver type has a method returning `Option<&mut T>` (map `get_mut` sibling).
pub fn map_has_get_mut_sibling(receiver_type: Option<&str>, registry: &SignatureRegistry) -> bool {
    map_option_mut_ref_method_name(receiver_type, registry).is_some()
}

// ── Map / set type classification (shared with analyzer) ─────────────────

pub fn is_set_type_name(name: &str) -> bool {
    crate::type_classification::is_set_type_name(name)
}

/// Stdlib types whose zero-arg empty ctor clears to Default (writeback take).
pub fn is_stdlib_default_empty_type(name: &str) -> bool {
    crate::type_classification::is_stdlib_default_empty_type(name)
}

pub fn is_set_type(ty: &crate::parser::Type) -> bool {
    match ty {
        crate::parser::Type::Parameterized(base, _) if is_set_type_name(base) => true,
        crate::parser::Type::Reference(inner) | crate::parser::Type::MutableReference(inner) => {
            is_set_type(inner)
        }
        crate::parser::Type::Custom(name) => is_set_type_name(name),
        _ => false,
    }
}

pub(super) fn is_map_receiver(receiver_type: Option<&str>) -> bool {
    receiver_type.is_some_and(is_map_type_name)
}
