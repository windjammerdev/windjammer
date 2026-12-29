//! Whether a method mutates, only reads, or measures its receiver.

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
