//! Whether a call argument is auto-borrowed or expects a Rust `&str` or other reference.

use super::signature_lookup::{lookup_sig, lookup_suffix};
use super::type_predicates::{is_reference_type, is_str_reference};
use crate::analyzer::{FunctionSignature, OwnershipMode, SignatureRegistry};
use crate::parser::Type;

/// Does call argument `arg_index` (0 = first arg after receiver) need auto-borrowing?
pub fn method_arg_needs_auto_borrow_at_index(
    method: &str,
    receiver_type: Option<&str>,
    registry: &SignatureRegistry,
    arg_index: usize,
) -> bool {
    let sig =
        lookup_sig(method, receiver_type, registry).or_else(|| lookup_suffix(method, registry));
    sig.is_some_and(|s| {
        let param_idx = s.arg_param_index(arg_index);
        s.param_types.get(param_idx).is_some_and(is_reference_type)
            && matches!(
                s.param_ownership.get(param_idx),
                Some(OwnershipMode::Borrowed)
            )
    })
}

/// Whether a method argument expects `&str` in Rust (from resolved signature).
pub fn method_arg_expects_rust_str_ref_qualified(
    method: &str,
    receiver_type: Option<&str>,
    registry: &SignatureRegistry,
    arg_index: usize,
) -> bool {
    let sig =
        lookup_sig(method, receiver_type, registry).or_else(|| lookup_suffix(method, registry));
    sig.and_then(|s| {
        let idx = s.arg_param_index(arg_index);
        s.param_types.get(idx)
    })
    .is_some_and(is_str_reference)
}

/// Whether a method argument expects `&str` in Rust (from a resolved signature).
pub fn method_arg_expects_rust_str_ref_from_sig(sig: &FunctionSignature, arg_index: usize) -> bool {
    let idx = sig.arg_param_index(arg_index);
    // Emit-owned / plain WJ `string` that did not lower to `&str` must not be
    // treated as Pattern/`&str` just because multipass left `Reference(str)`
    // (notes-api `handle(method: &str, origin: String)` after sibling demote).
    if crate::codegen::rust::signature_promotion::emitted_owned_arg_contract(sig, idx) {
        return false;
    }
    // Only deny Pattern/`&str` from a bare WJ `string` formal when emit flags
    // confirm this slot stayed owned. Missing flags must not hide a demoted
    // `&str` (set_bool / record_section_frame_ms before caller refresh).
    if crate::codegen::rust::call_signature_resolution::formal_is_plain_windjammer_string(sig, idx)
        && sig.emitted_rust_ref_params.is_some()
        && !crate::ir::emission_contract::callee_emits_shared_rust_ref_param(sig, idx)
        && !(sig.has_self_receiver
            && crate::ir::emission_contract::callee_emits_shared_rust_ref_param(sig, arg_index))
    {
        return false;
    }
    sig.param_types.get(idx).is_some_and(is_str_reference)
}

/// Whether a method argument expects a shared borrow of element/key type (`&T`, not `&str`).
pub fn method_arg_expects_borrowed_reference_from_sig(
    sig: &FunctionSignature,
    arg_index: usize,
) -> bool {
    let idx = sig.arg_param_index(arg_index);
    matches!(sig.param_ownership.get(idx), Some(OwnershipMode::Borrowed))
        && sig
            .param_types
            .get(idx)
            .is_some_and(|t| matches!(t, Type::Reference(_)) && !is_str_reference(t))
}

/// Whether a method argument expects a shared borrow (from resolved signature + registry).
pub fn method_arg_expects_borrowed_reference_qualified(
    method: &str,
    receiver_type: Option<&str>,
    registry: &SignatureRegistry,
    arg_index: usize,
) -> bool {
    let sig =
        lookup_sig(method, receiver_type, registry).or_else(|| lookup_suffix(method, registry));
    sig.is_some_and(|s| method_arg_expects_borrowed_reference_from_sig(s, arg_index))
}

/// Whether the resolved callee expects a shared or mutable reference at `arg_index`.
pub fn callee_arg_expects_reference_param(
    sig: &crate::analyzer::FunctionSignature,
    arg_index: usize,
) -> bool {
    use crate::analyzer::OwnershipMode;
    use crate::parser::Type;

    let pidx = sig.arg_param_index(arg_index);
    if sig
        .param_types
        .get(pidx)
        .is_some_and(|t| matches!(t, Type::Reference(_) | Type::MutableReference(_)))
    {
        return true;
    }
    matches!(
        crate::codegen::rust::call_signature_resolution::effective_param_ownership_for_arg(
            sig, arg_index,
        ),
        OwnershipMode::Borrowed | OwnershipMode::MutBorrowed
    ) || matches!(
        sig.param_ownership.get(pidx),
        Some(OwnershipMode::Borrowed | OwnershipMode::MutBorrowed)
    )
}
