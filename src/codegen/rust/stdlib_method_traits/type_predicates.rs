//! Predicates over parsed types and formal parameter types (references, closures, `usize`).

use crate::parser::Type;

pub(super) fn is_reference_type(ty: &Type) -> bool {
    matches!(ty, Type::Reference(_))
}

pub(crate) fn is_str_reference(ty: &Type) -> bool {
    matches!(ty, Type::Reference(inner) if matches!(&**inner, Type::Custom(n) if n == "str"))
}

pub(super) fn is_closure_type(ty: &Type) -> bool {
    formal_is_rust_closure_trait(ty)
}

/// `FnOnce` / `FnMut` / `Fn` / fn-pointer formals (e.g. `thread::spawn`) — pass by value at Rust call sites.
pub(crate) fn formal_is_rust_closure_trait(ty: &Type) -> bool {
    matches!(ty, Type::Custom(n) if crate::type_classification::CallableTrait::of(n).is_some())
        || matches!(ty, Type::FunctionPointer { .. })
}

/// Closures that may run more than once (`Fn` / `FnMut` / bare `fn(...)`).
/// `FnOnce` (e.g. `thread::spawn`) may move captures; multi-invoke must clone
/// non-Copy owned captures (P3.580 `Server::serve`).
pub(crate) fn formal_is_multi_invoke_closure_trait(ty: &Type) -> bool {
    matches!(ty, Type::Custom(n) if crate::type_classification::CallableTrait::of(n).is_some_and(|c| c.may_run_again()))
        || matches!(ty, Type::FunctionPointer { .. })
}

pub(super) fn is_usize_type(ty: &Type) -> bool {
    matches!(ty, Type::Custom(n) if n == "usize")
}
