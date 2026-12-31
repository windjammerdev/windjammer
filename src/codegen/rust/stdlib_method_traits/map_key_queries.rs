//! Map key and map `get` queries: which calls take a borrowed key and which return a shared or mutable value reference.

use super::arg_borrowing::callee_arg_expects_reference_param;
use super::collection_types::{
    is_map_deref_wrapper_type_name, is_map_receiver, is_map_type_name, is_set_type_name,
};
use super::ref_returns::{method_returns_option_mut_ref, method_returns_option_shared_ref};
use super::signature_lookup::{first_arg_ownership, lookup_sig, receiver_type_from_qualified_sig};
use crate::analyzer::{FunctionSignature, OwnershipMode, SignatureRegistry};

/// HashMap/BTreeMap key methods — name classification for stdlib trait identity only.
/// Ownership / borrow decisions must use [`method_is_map_key_qualified`],
/// [`method_arg_expects_borrowed_reference_qualified`], or [`is_collection_key_lookup`].
pub fn is_map_key_method(method: &str) -> bool {
    crate::analyzer::stdlib_method_traits::is_map_key_method(method)
}

/// Stdlib `HashMap::{method}` when the receiver is a map / map Deref wrapper, or when
/// the receiver type is unknown but `method` has conflicting first-arg ownership
/// (Owned vs Borrowed) across types — multipass `Ok(g)` after `Mutex::lock` often
/// fails to name `MutexGuard<HashMap<…>>` (P3.576).
pub fn hashmap_key_method_signature_for_wrapper(
    method: &str,
    receiver_type: Option<&str>,
    project_registry: &SignatureRegistry,
) -> Option<FunctionSignature> {
    if !is_map_key_method(method) {
        return None;
    }
    let stdlib = SignatureRegistry::stdlib();
    match receiver_type {
        Some(rt) => {
            let base = rt.split('<').next().unwrap_or(rt);
            if !is_map_deref_wrapper_type_name(base) && !is_map_type_name(base) {
                return None;
            }
        }
        None => {
            // Unknown receiver (multipass `Ok(g)` after lock often untyped):
            // - `get`/`remove`: bridge when Owned vs Borrowed conflict across types
            // - map-only key methods (`contains_key`): no Vec Owned homonym, so
            //   `suffix_has_conflicting…` is false — still bridge via HashMap consensus.
            let conflicting = project_registry
                .suffix_has_conflicting_first_arg_ownership(method, 1)
                || stdlib.suffix_has_conflicting_first_arg_ownership(method, 1);
            if conflicting {
                // ok
            } else if method_is_map_key_qualified(method, Some("HashMap"), stdlib)
                || method_is_map_key_qualified(method, Some("HashMap"), project_registry)
            {
                // Only when no non-map type registers an Owned self-method of this name.
                let owned_non_map = [project_registry, stdlib].into_iter().any(|reg| {
                    reg.signatures.iter().any(|(key, sig)| {
                        key.ends_with(&format!("::{method}"))
                            && sig.has_self_receiver
                            && first_arg_ownership(sig) == Some(OwnershipMode::Owned)
                            && key.rsplit_once("::").is_some_and(|(ty, _)| {
                                let base = ty
                                    .rsplit("::")
                                    .next()
                                    .unwrap_or(ty)
                                    .split('<')
                                    .next()
                                    .unwrap_or(ty);
                                !is_map_type_name(base) && !is_set_type_name(base)
                            })
                    })
                });
                if owned_non_map {
                    return None;
                }
            } else {
                return None;
            }
        }
    }
    if !method_is_map_key_qualified(method, Some("HashMap"), project_registry)
        && !method_is_map_key_qualified(method, Some("HashMap"), stdlib)
    {
        return None;
    }
    let key = format!("HashMap::{method}");
    project_registry
        .get_signature(&key)
        .cloned()
        .or_else(|| stdlib.get_signature(&key).cloned())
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

/// Receiver type for map/set key lookup: prefer inferred receiver, then type-qualified callee.
pub fn collection_key_receiver_type(
    callee_name: &str,
    receiver_type_name: Option<&str>,
    sig: &FunctionSignature,
) -> Option<String> {
    let from_qualified_callee = || {
        if crate::codegen::rust::call_signature_resolution::is_type_qualified_associated_call(
            callee_name,
        ) {
            callee_name.rsplit_once("::").map(|(ty, _)| {
                ty.rsplit("::")
                    .next()
                    .unwrap_or(ty)
                    .split('<')
                    .next()
                    .unwrap_or(ty)
                    .to_string()
            })
        } else {
            receiver_type_from_qualified_sig(sig).map(|s| s.to_string())
        }
    };

    if let Some(rt) = receiver_type_name {
        let base = rt.split('<').next().unwrap_or(rt);
        if is_map_type_name(base) || is_set_type_name(base) {
            return Some(base.to_string());
        }
    }

    from_qualified_callee()
        .filter(|base| is_map_type_name(base) || is_set_type_name(base))
        .or_else(|| receiver_type_name.map(|rt| rt.split('<').next().unwrap_or(rt).to_string()))
}

/// Map/set key lookup: first arg must be borrowed when the receiver is a map/set type.
/// Driven by signature registry ownership/types — not method name lists.
pub fn is_collection_key_lookup(
    sig: &FunctionSignature,
    arg_index: usize,
    receiver_type: Option<&str>,
) -> bool {
    is_collection_key_lookup_with_project(sig, arg_index, receiver_type, None)
}

pub fn is_collection_key_lookup_with_project(
    sig: &FunctionSignature,
    arg_index: usize,
    receiver_type: Option<&str>,
    project_registry: Option<&SignatureRegistry>,
) -> bool {
    if arg_index != 0 {
        return false;
    }
    // P3.254 / Phase 5: bare free-fns (`get(text, key)`) are not map/set lookups.
    // Without a receiver or `Type::method` qualification, falling through to
    // `method_is_map_key_qualified("get", None)` wrongly forces `&text` into owned
    // user `string` formals. Signature shape decides — not the simple name.
    if receiver_type.is_none() && !sig.has_self_receiver && !sig.name.contains("::") {
        return false;
    }
    let registry = SignatureRegistry::stdlib();
    let method = sig.name.rsplit("::").next().unwrap_or(&sig.name);
    if let Some((type_prefix, meth)) = sig.name.rsplit_once("::") {
        let base = type_prefix
            .rsplit("::")
            .next()
            .unwrap_or(type_prefix)
            .split('<')
            .next()
            .unwrap_or(type_prefix);
        // Map/set qualification is the type prefix. Borrowed-key vs owned-index
        // comes from that type's signature, not a leaf-name list.
        if (is_map_type_name(base) || is_set_type_name(base))
            && (callee_arg_expects_reference_param(sig, arg_index)
                || method_is_map_key_qualified_with_project(
                    meth,
                    Some(base),
                    registry,
                    project_registry,
                ))
        {
            return true;
        }
    }
    let receiver_base = receiver_type
        .map(|rt| rt.split('<').next().unwrap_or(rt))
        .or_else(|| {
            sig.name.rsplit_once("::").map(|(ty, _)| {
                let bare = ty.rsplit("::").next().unwrap_or(ty);
                bare.split('<').next().unwrap_or(bare)
            })
        });
    if let Some(base) = receiver_base {
        let base_leaf = base.rsplit("::").next().unwrap_or(base);
        // P3.644/649: `Vec`/`VecDeque` index methods (`get`/`remove`) are never map-key
        // lookups — even when a poisoned HashMap::get sig won resolution.
        if matches!(base_leaf, "Vec" | "VecDeque" | "LinkedList") {
            return false;
        }
        if is_map_type_name(base) || is_set_type_name(base) {
            if callee_arg_expects_reference_param(sig, arg_index) {
                return true;
            }
            return method_is_map_key_qualified_with_project(
                method,
                receiver_type,
                registry,
                project_registry,
            );
        }
        // User `NoteStore::get(id: i64)` must not inherit HashMap::get `&K`.
        // Signature-owned first arg on a non-map receiver is not a key lookup —
        // unless registry consensus still classifies the receiver as a map-key
        // wrapper (`MutexGuard` / `MapCell`, P3.576 / wj-sync `g.get(key)`).
        if !callee_arg_expects_reference_param(sig, arg_index)
            && !method_is_map_key_qualified_with_project(
                method,
                receiver_type,
                registry,
                project_registry,
            )
        {
            return false;
        }
    }
    // `g.data.get` / guard-wrapped map fields: callee may be `HashMap::get` while the
    // inferred receiver name is `MapCell` / `MutexGuard<…>` — still a map key lookup.
    // Do not require `has_self_receiver`: multipass stubs sometimes omit it on
    // `HashMap::get` even when the method is map-qualified in `sig.name`.
    if arg_index == 0 {
        let from_callee = sig.name.rsplit_once("::").map(|(ty, _)| {
            ty.rsplit("::")
                .next()
                .unwrap_or(ty)
                .split('<')
                .next()
                .unwrap_or(ty)
        });
        if from_callee.is_some_and(|b| is_map_type_name(b) || is_set_type_name(b))
            && (callee_arg_expects_reference_param(sig, arg_index)
                || method_is_map_key_qualified_with_project(
                    method,
                    from_callee,
                    registry,
                    project_registry,
                ))
        {
            return true;
        }
        // a type-qualified owned formal (`Vec::remove`, `String::remove`,
        // `NoteStore::get`) is not a map key. Borrowed wrappers (`MapCell::get`)
        // still fall through to consensus below.
        if from_callee.is_some_and(|b| !is_map_type_name(b) && !is_set_type_name(b))
            && !callee_arg_expects_reference_param(sig, arg_index)
        {
            return false;
        }
    }
    // P3.644/649/650: `Vec::get` / `Vec::remove` Owned `usize` (and user `get(id: i64)`)
    // must not inherit HashMap::get `&K` when the receiver type failed to infer —
    // signature shape (owned Copy index) decides, not the simple name `get`/`remove`.
    if !callee_arg_expects_reference_param(sig, arg_index)
        && crate::codegen::rust::call_site_borrow::callee_user_arg_bare_formal_is_copy_pass_by_value(
            sig, arg_index,
        )
    {
        return false;
    }
    // Receiver type unknown at codegen (`map` from `Ok(map)`): registry consensus —
    // only for method-shaped / self-receiver sigs (guard above).
    method_is_map_key_qualified_with_project(method, receiver_type, registry, project_registry)
}
