//! Classification of map and set type names and receivers.

pub fn is_set_type_name(name: &str) -> bool {
    crate::type_classification::is_set_type_name(name)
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

/// Whether a resolved type name or [`Type`] is a map collection receiver.
pub fn is_map_type_name(name: &str) -> bool {
    crate::type_classification::is_map_type_name(name)
}

pub fn is_map_type(ty: &crate::parser::Type) -> bool {
    match ty {
        crate::parser::Type::Parameterized(base, _) if is_map_type_name(base) => true,
        crate::parser::Type::Reference(inner) | crate::parser::Type::MutableReference(inner) => {
            is_map_type(inner)
        }
        crate::parser::Type::Custom(name) => is_map_type_name(name),
        _ => false,
    }
}

pub(super) fn is_map_receiver(receiver_type: Option<&str>) -> bool {
    receiver_type.is_some_and(is_map_type_name)
}

/// Deref wrappers whose methods forward to an inner map/set (`MutexGuard<HashMap<…>>`).
/// Used for signature bridge + map-key consensus — not an ownership oracle by itself.
pub fn is_map_deref_wrapper_type_name(base: &str) -> bool {
    matches!(
        base,
        "MutexGuard"
            | "RwLockReadGuard"
            | "RwLockWriteGuard"
            | "MappedMutexGuard"
            | "MappedRwLockReadGuard"
            | "MappedRwLockWriteGuard"
            | "MapCell"
            | "Ref"
            | "RefMut"
    )
}

/// Stdlib types whose zero-arg empty ctor clears to Default (writeback take).
pub fn is_stdlib_default_empty_type(name: &str) -> bool {
    crate::type_classification::is_stdlib_default_empty_type(name)
}
