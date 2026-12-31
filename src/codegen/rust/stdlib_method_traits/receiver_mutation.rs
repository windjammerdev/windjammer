//! Whether a method mutates, only reads, or measures its receiver.

use super::return_shape::method_returns_usize_qualified;
use super::signature_lookup::lookup_sig;
use crate::analyzer::SignatureRegistry;

/// Does this method mutate its receiver (`&mut self`)?
pub fn method_mutates_receiver_qualified(
    method: &str,
    receiver_type: Option<&str>,
    registry: &SignatureRegistry,
) -> bool {
    crate::analyzer::stdlib_method_traits::method_mutates_receiver_qualified(
        method,
        receiver_type,
        registry,
    )
}

pub fn method_call_mutates_receiver(
    method: &str,
    receiver_type_base: Option<&str>,
    registry: &SignatureRegistry,
) -> bool {
    crate::analyzer::stdlib_method_traits::method_call_mutates_receiver(
        method,
        receiver_type_base,
        registry,
    )
}

/// Is this method definitely read-only (not `&mut self`)?
pub fn is_known_readonly_qualified(
    method: &str,
    receiver_type: Option<&str>,
    registry: &SignatureRegistry,
) -> bool {
    crate::analyzer::stdlib_method_traits::is_known_readonly_qualified(
        method,
        receiver_type,
        registry,
    )
}

/// Unqualified fallback: unanimous non-`MutBorrowed` self across stdlib `::{method}` keys.
/// Prefer [`is_known_readonly_qualified`] when receiver type + registry are available.
///
/// Delegates to the analyzer helper so both crates share one consensus implementation.
pub fn is_known_readonly(method: &str) -> bool {
    crate::analyzer::stdlib_method_traits::is_known_readonly(method)
}

/// Unqualified fallback: unanimous `MutBorrowed` self across stdlib `::{method}` keys.
/// Prefer [`method_mutates_receiver_qualified`] when receiver type + registry are available.
///
/// Delegates to the analyzer helper so both crates share one consensus implementation.
pub fn method_mutates_receiver(method: &str) -> bool {
    crate::analyzer::stdlib_method_traits::method_mutates_receiver(method)
}

/// Clippy-style `len() == 0` → `is_empty()` rewrite is only valid when:
/// 1. the left-hand method is `len` (or `capacity` on types that also expose `is_empty`)
/// 2. the *receiver type* has an `is_empty` signature in the registry
///
/// Do not use suffix/`usize` consensus here — user methods like
/// `SimNetwork::pending_count() -> usize` must not become `is_empty()`.
pub fn method_is_len_like_empty_check(
    method: &str,
    receiver_type: Option<&str>,
    registry: &SignatureRegistry,
) -> bool {
    if method != "len" && method != "capacity" {
        return false;
    }
    if !method_returns_usize_qualified(method, receiver_type, registry) {
        return false;
    }
    lookup_sig("is_empty", receiver_type, registry).is_some()
}
