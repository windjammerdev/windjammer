use super::helpers::{
    first_arg_ownership, first_arg_type, is_reference_type, is_str_reference, is_usize_type,
    lookup_sig, lookup_suffix,
};
use super::ref_returns::{is_map_receiver, is_set_type_name};
use super::std_imports::{is_map_deref_wrapper_type_name, is_map_key_method, is_map_type_name};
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

/// Is this a HashMap/BTreeMap key method whose first arg is a key reference?
pub fn method_is_map_key_qualified(
    method: &str,
    receiver_type: Option<&str>,
    registry: &SignatureRegistry,
) -> bool {
    method_is_map_key_qualified_with_project(method, receiver_type, registry, None)
}

pub fn method_is_map_key_qualified_with_project(
    method: &str,
    receiver_type: Option<&str>,
    registry: &SignatureRegistry,
    project_registry: Option<&SignatureRegistry>,
) -> bool {
    let borrowed_key_on_type = |base: &str| -> bool {
        lookup_sig(method, Some(base), registry).is_some_and(|s| {
            s.has_self_receiver && first_arg_ownership(s) == Some(OwnershipMode::Borrowed)
        })
    };

    // `Vec::remove(Owned)` vs `HashMap::remove(Borrowed)` — never map-consensus homonym
    // when the receiver is a known conflicting type. Map/set receivers stay type-specific;
    // wrappers (`MapCell`, `MutexGuard<…>`) fall through to consensus below.
    // Unknown receiver + conflicting ownership: fail closed (not map-key). Tip flaked
    // `codepoints.remove(&pos)` when no-receiver resolution picked HashMap::remove.
    if registry.suffix_has_conflicting_first_arg_ownership(method, 1) {
        let Some(rt) = receiver_type else {
            return false;
        };
        let base = rt.split('<').next().unwrap_or(rt);
        if is_map_type_name(base) || is_set_type_name(base) {
            return borrowed_key_on_type(base);
        }
        if lookup_sig(method, Some(base), registry).is_some_and(|s| {
            s.has_self_receiver && first_arg_ownership(s) == Some(OwnershipMode::Owned)
        }) {
            return false;
        }
    }

    if !is_map_receiver(receiver_type) {
        // Resolved user types (`MemoryEngine::get(key: Key)`) beat HashMap homonym consensus —
        // do not force `&key` into owned Custom formals at delegation sites (dogfood txn).
        if let Some(rt) = receiver_type {
            let base = rt.split('<').next().unwrap_or(rt);
            // P3.576 / wj-sync: `MutexGuard` / `RwLock*Guard` / `MapCell` are Deref wrappers
            // over maps. A poisoned project `MutexGuard::get(Owned)` must not beat map-key
            // consensus — fall through so `g.get(key)` emits `get(&key)`.
            if !is_map_deref_wrapper_type_name(base) {
                for reg in [project_registry, Some(registry)].into_iter().flatten() {
                    if let Some(sig) = lookup_sig(method, Some(base), reg) {
                        if sig.has_self_receiver {
                            // User/project self-method wins (Owned Key → not map-key; Borrowed → is),
                            // but only for the map-key vocabulary (`get`/`remove`/…): an arbitrary
                            // user method with a borrowed first formal is an ordinary borrow.
                            return is_map_key_method(method)
                                && first_arg_ownership(sig) == Some(OwnershipMode::Borrowed);
                        }
                    }
                }
                // P3.581: concrete non-wrapper user types (`NoteStore`, …) must not inherit
                // HashMap::get `&K` when `Type::get` is absent from the registry (multipass
                // consumer files). Wrappers skip this block and fall through below.
                return false;
            }
            // Wrappers (`MapCell`, `MutexGuard<…>`): fall through to map consensus.
        }
        // Map Deref wrappers / unknown receivers: stdlib map/set consensus so
        // `g.data.get(key)` / `g.get(key)` keep `&K` (P3.288 / P3.576).
        for map_ty in crate::type_classification::MAP_TYPE_NAMES {
            if borrowed_key_on_type(map_ty) {
                return true;
            }
        }
        return false;
    }
    receiver_type.is_some_and(|rt| borrowed_key_on_type(rt.split('<').next().unwrap_or(rt)))
}

/// Is the first non-self param a capacity/index arg that should be cast to `usize`?
pub fn method_is_capacity_cast_qualified(
    method: &str,
    receiver_type: Option<&str>,
    registry: &SignatureRegistry,
) -> bool {
    let sig =
        lookup_sig(method, receiver_type, registry).or_else(|| lookup_suffix(method, registry));
    sig.is_some_and(|s| first_arg_type(s).is_some_and(is_usize_type))
}

/// Does the first non-self param take a usize index?
pub fn method_is_index_taking_qualified(
    method: &str,
    receiver_type: Option<&str>,
    registry: &SignatureRegistry,
) -> bool {
    method_is_capacity_cast_qualified(method, receiver_type, registry)
}

/// Iterator/adapter protocol: predicate closures receive `&T` (not owned `T`).
pub fn method_predicate_closure_receives_ref(method: &str) -> bool {
    crate::analyzer::stdlib_method_traits::method_predicate_closure_receives_ref(method)
}

/// Does this method take a closure/predicate as its first non-self argument?
pub fn method_is_closure_taking_qualified(
    method: &str,
    receiver_type: Option<&str>,
    registry: &SignatureRegistry,
) -> bool {
    crate::analyzer::stdlib_method_traits::method_is_closure_taking_qualified(
        method,
        receiver_type,
        registry,
    )
}

/// Is this a slice search method (`contains`, `binary_search`) whose first arg
/// needs `&T`?
pub fn method_is_slice_search_qualified(
    method: &str,
    receiver_type: Option<&str>,
    registry: &SignatureRegistry,
) -> bool {
    let sig =
        lookup_sig(method, receiver_type, registry).or_else(|| lookup_suffix(method, registry));
    sig.is_some_and(|s| {
        s.has_self_receiver
            && first_arg_ownership(s) == Some(OwnershipMode::Borrowed)
            && first_arg_type(s).is_some_and(|ty| is_reference_type(ty) && !is_str_reference(ty))
    })
}

/// Is this a string search method (`starts_with`, `ends_with`, `contains`)
/// whose first arg needs `&str`?
pub fn method_is_string_search_qualified(
    method: &str,
    receiver_type: Option<&str>,
    registry: &SignatureRegistry,
) -> bool {
    let sig =
        lookup_sig(method, receiver_type, registry).or_else(|| lookup_suffix(method, registry));
    sig.is_some_and(|s| {
        s.has_self_receiver
            && first_arg_ownership(s) == Some(OwnershipMode::Borrowed)
            && first_arg_type(s).is_some_and(is_str_reference)
    })
}
