use super::arg_borrowing::method_arg_expects_rust_str_ref_qualified;
use super::helpers::{
    arg_count, is_closure_type, is_usize_type, lookup_sig, lookup_suffix, return_type_is,
};
use crate::analyzer::{FunctionSignature, OwnershipMode, SignatureRegistry};
use crate::parser::Type;

// ── Primary query functions ──────────────────────────────────────────────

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

/// Does this method return `usize`?
pub fn method_returns_usize_qualified(
    method: &str,
    receiver_type: Option<&str>,
    registry: &SignatureRegistry,
) -> bool {
    if let Some(sig) = lookup_sig(method, receiver_type, registry) {
        return return_type_is(sig, is_usize_type);
    }
    if let Some(sig) = lookup_suffix(method, registry) {
        return return_type_is(sig, is_usize_type);
    }
    consensus_return_is_usize(method, registry)
}

pub(super) fn consensus_return_is_usize(method: &str, registry: &SignatureRegistry) -> bool {
    let mut any = false;
    for (_key, sig) in registry.signatures_for_method_name(method) {
        any = true;
        if !return_type_is(sig, is_usize_type) {
            return false;
        }
    }
    any
}

/// Does this method return an iterator?
pub fn method_returns_iterator_qualified(
    method: &str,
    receiver_type: Option<&str>,
    registry: &SignatureRegistry,
) -> bool {
    let sig =
        lookup_sig(method, receiver_type, registry).or_else(|| lookup_suffix(method, registry));
    sig.is_some_and(|s| {
        return_type_is(s, |ty| {
            crate::type_classification::is_untyped_iterator(ty)
                || matches!(ty, Type::Parameterized(base, _) if base == crate::type_classification::ITERATOR_TYPE_NAME)
        })
    })
}

/// Whether calling this method yields something usable as a `for` iterable.
///
/// Covers explicit `Iterator` / `Iterator<item>` returns and consuming adapters
/// whose meta return is `Self` with owned `self` (e.g. `into_iter`).
pub fn method_returns_iterable_qualified(
    method: &str,
    receiver_type: Option<&str>,
    registry: &SignatureRegistry,
) -> bool {
    if method_returns_iterator_qualified(method, receiver_type, registry) {
        return true;
    }
    let sig =
        lookup_sig(method, receiver_type, registry).or_else(|| lookup_suffix(method, registry));
    sig.is_some_and(|s| {
        s.has_self_receiver
            && matches!(s.param_ownership.first(), Some(OwnershipMode::Owned))
            && return_type_is(s, |ty| matches!(ty, Type::Custom(n) if n == "Self"))
    })
}

/// Whether an `Option` adapter should lower as `.as_ref().method(...)` under `&self`.
///
/// True when `Option::{method}` takes owned `self` (needs `.as_ref()` under borrow).
pub fn option_owned_self_method(method: &str, registry: &SignatureRegistry) -> bool {
    owned_self_method_on(method, "Option", registry)
}

/// True when `Result::{method}` takes owned `self`.
pub fn result_owned_self_method(method: &str, registry: &SignatureRegistry) -> bool {
    owned_self_method_on(method, "Result", registry)
}

pub(super) fn owned_self_method_on(
    method: &str,
    parent: &str,
    registry: &SignatureRegistry,
) -> bool {
    let Some(sig) = lookup_sig(method, Some(parent), registry) else {
        return false;
    };
    sig.has_self_receiver && matches!(sig.param_ownership.first(), Some(OwnershipMode::Owned))
}

/// WJ stdlib_meta declares these with borrowed `Option` receivers; Rust's by-value
/// `Option::map` / `and_then` / `or_else` still need the `as_ref` desugar.
pub fn option_adapter_needs_as_ref(method: &str, registry: &SignatureRegistry) -> bool {
    let Some(sig) = lookup_sig(method, Some("Option"), registry) else {
        return false;
    };
    if !sig.has_self_receiver {
        return false;
    }
    let borrowed_option_self = matches!(sig.param_ownership.first(), Some(OwnershipMode::Borrowed))
        && sig.param_types.first().is_some_and(|t| {
            matches!(
                t,
                Type::Reference(inner)
                    if matches!(
                        inner.as_ref(),
                        Type::Custom(n) if n == "Option" || n.starts_with("Option<")
                    ) || matches!(inner.as_ref(), Type::Option(_))
            )
        });
    borrowed_option_self && sig.param_types.get(1).is_some_and(is_closure_type)
}

/// Item type from `Iterator<T>` return metadata (`Parameterized("Iterator", [T])`).
pub fn iterator_item_type_from_sig(sig: &FunctionSignature) -> Option<Type> {
    crate::type_classification::iterator_item(sig.return_type.as_ref()?).cloned()
}

/// Whether an iterator method yields owned Copy elements (e.g. `chars` → `char`).
/// Driven by `Iterator<item>` return metadata — not method-name lists.
pub fn method_yields_owned_iterator_elements_qualified(
    method: &str,
    receiver_type: Option<&str>,
    registry: &SignatureRegistry,
) -> bool {
    owned_iterator_element_type_qualified(method, receiver_type, registry).is_some_and(|t| {
        crate::codegen::rust::type_analysis_pure::is_copy_type(&t)
            && !matches!(t, Type::Reference(_) | Type::MutableReference(_))
    })
}

/// Element type for by-value string iterators from registry (`chars` → `char`).
pub fn owned_iterator_element_type_qualified(
    method: &str,
    receiver_type: Option<&str>,
    registry: &SignatureRegistry,
) -> Option<Type> {
    let sig =
        lookup_sig(method, receiver_type, registry).or_else(|| lookup_suffix(method, registry))?;
    let item = iterator_item_type_from_sig(sig)?;
    // Owned Copy items (char, u8) — not `&str` / `&String` from split/lines.
    if matches!(&item, Type::Reference(_) | Type::MutableReference(_)) {
        return None;
    }
    if crate::codegen::rust::type_analysis_pure::is_copy_type(&item) {
        Some(item)
    } else {
        None
    }
}

/// Whether a method argument is a Rust `Pattern`/`&str` slot (from resolved signature).
pub fn method_arg_is_string_pattern_qualified(
    method: &str,
    receiver_type: Option<&str>,
    registry: &SignatureRegistry,
    arg_index: usize,
) -> bool {
    method_arg_expects_rust_str_ref_qualified(method, receiver_type, registry, arg_index)
}

pub(super) fn return_type_is_self(sig: &FunctionSignature) -> bool {
    return_type_is(sig, |ty| matches!(ty, Type::Custom(n) if n == "Self"))
}

/// When `::{method}` is registered on many types, true only if every match returns `Self`.
pub(super) fn consensus_return_is_self(method: &str, registry: &SignatureRegistry) -> bool {
    let mut any = false;
    for (_key, sig) in registry.signatures_for_method_name(method) {
        any = true;
        if !return_type_is_self(sig) {
            return false;
        }
    }
    any
}

/// Is this method type-preserving (return type == `Self`)?
/// Driven by resolved signatures (and consensus when the receiver type is unknown).
pub fn method_is_type_preserving_qualified(
    method: &str,
    receiver_type: Option<&str>,
    registry: &SignatureRegistry,
) -> bool {
    if let Some(sig) = lookup_sig(method, receiver_type, registry) {
        return return_type_is_self(sig);
    }
    if let Some(sig) = lookup_suffix(method, registry) {
        return return_type_is_self(sig);
    }
    // Ambiguous suffix (e.g. `clone` on many std types) — require unanimous `Self`.
    consensus_return_is_self(method, registry)
}

/// Is this a storage method that moves a parameter into a collection?
/// Derived from: non-self param is `Owned` (not borrowed) for the stored value.
pub fn method_is_storage_qualified(
    method: &str,
    receiver_type: Option<&str>,
    registry: &SignatureRegistry,
) -> bool {
    let sig =
        lookup_sig(method, receiver_type, registry).or_else(|| lookup_suffix(method, registry));
    if let Some(s) = sig {
        if !s.has_self_receiver || arg_count(s) == 0 {
            return false;
        }
        if s.param_ownership[0] != OwnershipMode::MutBorrowed {
            return false;
        }
        let start = 1; // skip self
        for i in start..s.param_ownership.len() {
            if s.param_ownership[i] == OwnershipMode::Owned {
                if let Some(ty) = s.param_types.get(i) {
                    if !is_usize_type(ty) && !is_closure_type(ty) {
                        return true;
                    }
                }
            }
        }
    }
    false
}
