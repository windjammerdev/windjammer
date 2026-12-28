use crate::analyzer::{FunctionSignature, OwnershipMode, SignatureRegistry};
use crate::parser::Type;

// ── Helpers ──────────────────────────────────────────────────────────────

/// Receiver type names to try for stdlib `Type::method` registry lookup.
///
/// Windjammer `string`/`str`/`&str` receivers lower to Rust `&str` at call sites,
/// but stdlib metadata registers text methods on `String` (e.g. `String::find`).
pub(crate) fn stdlib_receiver_lookup_candidates(receiver_type: &str) -> Vec<String> {
    crate::analyzer::stdlib_method_traits::stdlib_receiver_lookup_candidates(receiver_type)
}

/// Attempt a type-qualified signature lookup, trying multiple receiver type
/// representations (e.g. `Vec`, `Vec<T>`, bare generic base).
pub(super) fn lookup_sig<'a>(
    method: &str,
    receiver_type: Option<&str>,
    registry: &'a SignatureRegistry,
) -> Option<&'a FunctionSignature> {
    crate::analyzer::stdlib_method_traits::lookup_method_signature(method, receiver_type, registry)
}

/// Suffix lookup fallback: finds signatures registered as `Type::method`
/// when the receiver type is unknown. Only returns a result when there is
/// exactly one candidate — if multiple types define the same method name,
/// we cannot disambiguate and must use default behavior.
pub(super) fn lookup_suffix<'a>(
    method: &str,
    registry: &'a SignatureRegistry,
) -> Option<&'a FunctionSignature> {
    registry.find_unique_signature_ending_with(method)
}

/// Get the first non-self parameter ownership mode.
pub(super) fn first_arg_ownership(sig: &FunctionSignature) -> Option<OwnershipMode> {
    let start = if sig.has_self_receiver { 1 } else { 0 };
    sig.param_ownership.get(start).copied()
}

/// Get the first non-self parameter type.
pub(super) fn first_arg_type(sig: &FunctionSignature) -> Option<&Type> {
    let start = if sig.has_self_receiver { 1 } else { 0 };
    sig.param_types.get(start)
}

/// Number of non-self parameters.
pub(super) fn arg_count(sig: &FunctionSignature) -> usize {
    if sig.has_self_receiver {
        sig.param_ownership.len().saturating_sub(1)
    } else {
        sig.param_ownership.len()
    }
}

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

pub(super) fn return_type_is(sig: &FunctionSignature, pred: impl Fn(&Type) -> bool) -> bool {
    sig.return_type.as_ref().is_some_and(&pred)
}
