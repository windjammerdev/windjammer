use super::arg_borrowing::{
    method_arg_expects_rust_str_ref_from_sig, method_is_map_key_qualified_with_project,
};
use super::helpers::formal_is_rust_closure_trait;
use super::ref_returns::is_set_type_name;
use super::std_imports::{
    callee_path_is_runtime_std, is_map_type_name, is_runtime_std_module,
    runtime_std_module_for_type,
};
use crate::analyzer::{FunctionSignature, OwnershipMode, SignatureRegistry};
use crate::parser::{Expression, Type};

/// Scanned runtime Rust signature borrows this arg while the WJ formal is still owned.
///
/// Driven by `stdlib_scanner` / registry `param_ownership` and `emitted_rust_ref_params`
/// (e.g. `AsRef<Path>`, `AsRef<str>`, `&str` on runtime helpers) — never by method or
/// module name lists. Scanner maps AsRef contracts to `Reference(str)` in `param_types`,
/// so the emitted-ref flag is the reliable signal that WJ still passes owned `string`.
///
/// Only **shared** borrows (`Borrowed` → `&T` / `&str` / AsRef). `MutBorrowed` (`&mut T`)
/// is a different contract and must not force call-site `Ref` / `&arg` (auto_mut fill).
pub fn runtime_wj_owned_rust_borrowed_param(
    sig: &crate::analyzer::FunctionSignature,
    arg_index: usize,
) -> bool {
    use crate::analyzer::OwnershipMode;
    use crate::parser::Type;

    let pidx = sig.arg_param_index(arg_index);
    // User plain WJ `string` formals that emit owned `String` are not runtime AsRef/`&str`
    // contracts — stale analyzer Borrowed must not force call-site `&field` (join_path).
    if crate::codegen::rust::signature_promotion::emitted_owned_arg_contract(sig, pidx) {
        return false;
    }
    if crate::ir::emission_contract::plain_string_formal_passes_owned_at_call_site(sig, pidx) {
        return false;
    }
    // Shared-ref only. MutBorrowed/`&mut T` must stay MutRef at call sites.
    if !matches!(sig.param_ownership.get(pidx), Some(OwnershipMode::Borrowed)) {
        return false;
    }
    if sig
        .emitted_rust_ref_params
        .as_ref()
        .and_then(|flags| flags.get(pidx))
        .copied()
        == Some(true)
    {
        return true;
    }
    sig.formal_param_type(pidx)
        .or_else(|| sig.param_types.get(pidx))
        .is_none_or(|t| !matches!(t, Type::Reference(_) | Type::MutableReference(_)))
}

/// Whether a runtime-std call argument needs `&` at the Rust call site (signature-driven).
pub fn runtime_std_param_needs_auto_borrow(
    signature: Option<&crate::analyzer::FunctionSignature>,
    arg_index: usize,
) -> bool {
    signature.is_some_and(|sig| runtime_wj_owned_rust_borrowed_param(sig, arg_index))
}

/// Bare user free-fn with an owned WJ `string` formal — beats stdlib/map/json `get`
/// (and similar) borrow baselines. Signature-driven: ownership + text type, not name lists.
pub(super) fn bare_user_owned_wj_string_beats_stdlib_homonym(
    callee_name: &str,
    signature: Option<&crate::analyzer::FunctionSignature>,
    arg_index: usize,
) -> bool {
    let Some(sig) = signature else {
        return false;
    };
    if callee_name.contains("::")
        || sig.name.contains("::")
        || callee_path_is_runtime_std(&sig.name)
    {
        return false;
    }
    let pidx = sig.arg_param_index(arg_index);
    let plain_wj_string =
        crate::codegen::rust::call_signature_resolution::formal_is_plain_windjammer_string(
            sig, pidx,
        ) || sig.param_types.get(pidx).is_some_and(|t| {
            !matches!(t, Type::Reference(_) | Type::MutableReference(_))
                && crate::codegen::rust::types::is_windjammer_text_type(t)
        });
    if !plain_wj_string {
        return false;
    }
    // Shared-ref emission / AsRef contracts must still auto-borrow.
    if crate::ir::emission_contract::callee_emits_shared_rust_ref_param(sig, pidx) {
        return false;
    }
    crate::codegen::rust::signature_promotion::emitted_owned_arg_contract(sig, pidx)
        || sig
            .emitted_rust_ref_params
            .as_ref()
            .and_then(|flags| flags.get(pidx))
            .copied()
            == Some(false)
        || matches!(sig.param_ownership.get(pidx), Some(OwnershipMode::Owned))
}

pub(super) fn runtime_std_module_arg_needs_rust_borrow(
    sig: &crate::analyzer::FunctionSignature,
    arg_index: usize,
) -> bool {
    let pidx = sig.arg_param_index(arg_index);
    // Codegen-recorded owned emission wins over stale analyzer Borrowed — user
    // `build_html(name: String)` must peel `&name`, not treat Borrowed as AsRef.
    if crate::codegen::rust::signature_promotion::emitted_owned_arg_contract(sig, pidx) {
        return false;
    }
    // `emitted_rust_ref_params[idx] == false` + plain WJ `string` is owned `String` at
    // Rust even when analyzer ownership is still Borrowed (stale multipass). Do not
    // treat that as a runtime AsRef/`&str` contract — peel `&` at the call site.
    if sig
        .emitted_rust_ref_params
        .as_ref()
        .and_then(|flags| flags.get(pidx))
        .copied()
        == Some(false)
        && (crate::codegen::rust::call_signature_resolution::formal_is_plain_windjammer_string(
            sig, pidx,
        ) || crate::codegen::rust::signature_promotion::bare_formal_is_vec_or_map(sig, pidx)
            || crate::codegen::rust::signature_promotion::bare_formal_is_owned_user_type(sig, pidx))
    {
        return false;
    }
    // Explicit scanned/emitted shared text / AsRef contract.
    if crate::ir::emission_contract::callee_emits_shared_rust_ref_param(sig, pidx)
        && sig.param_types.get(pidx).is_some_and(|t| {
            crate::codegen::rust::string_utilities::param_is_rust_str_ref(t)
                || crate::codegen::rust::types::is_windjammer_text_type(match t {
                    crate::parser::Type::Reference(inner)
                    | crate::parser::Type::MutableReference(inner) => inner.as_ref(),
                    other => other,
                })
        })
    {
        return true;
    }
    // Borrowed + WJ-owned formal (no owned-emission record): keep auto-borrow for
    // cross-crate / body-demoted `&str` contracts (`graph_circuit::exists`). Owned
    // emission (`Some(false)` above) already returned false.
    runtime_wj_owned_rust_borrowed_param(sig, arg_index)
}

/// Like [`runtime_std_param_needs_auto_borrow`], but when a layered registry shadows the
/// runtime scanner baseline with WJ-owned formals, still honor the baseline borrow contract.
pub fn runtime_std_param_needs_auto_borrow_resolved(
    registry: &crate::analyzer::SignatureRegistry,
    callee_name: &str,
    signature: Option<&crate::analyzer::FunctionSignature>,
    arg_index: usize,
) -> bool {
    if let Some(sig) = signature {
        let pidx = sig.arg_param_index(arg_index);
        if sig
            .formal_param_type(pidx)
            .or_else(|| sig.param_types.get(pidx))
            .is_some_and(formal_is_rust_closure_trait)
            && (crate::codegen::rust::signature_promotion::emitted_owned_arg_contract(sig, pidx)
                || sig
                    .emitted_rust_ref_params
                    .as_ref()
                    .and_then(|flags| flags.get(pidx))
                    .copied()
                    == Some(false)
                || matches!(sig.param_ownership.get(pidx), Some(OwnershipMode::Owned)))
        {
            return false;
        }
    }
    // P3.254: bare user free-fns with owned `string` formals must not inherit stdlib
    // homonym borrow (`get(text, key)` vs `json::get` / `Map::get` / `env::get`).
    // Qualified runtime callees (`json::get`) still honor the baseline below.
    //
    // Do **not** require `formal_param_types` (live same-file call sites often have only
    // `param_types` filled) and do **not** use `signature_is_wj_std_stub_or_runtime_qualified`
    // here — that helper treats empty formals as stubs and falsely skips this guard.
    if bare_user_owned_wj_string_beats_stdlib_homonym(callee_name, signature, arg_index) {
        return false;
    }
    // Layered registry may still hold the user owned `get` after IR prefer_global swapped
    // the call-site sig to a borrowed stdlib/global homonym — honor the local shadow.
    if !callee_name.contains("::") {
        if let Some(local) = registry.get_signature(callee_name) {
            let already = signature.is_some_and(|s| std::ptr::eq(s, local));
            if !already
                && bare_user_owned_wj_string_beats_stdlib_homonym(
                    callee_name,
                    Some(local),
                    arg_index,
                )
            {
                return false;
            }
        }
    }

    // Codegen-confirmed owned user formals (`emitted_rust_ref_params == false` and
    // `emitted_owned_arg_contract`) are the call-site contract. A stdlib homonym
    // baseline must not re-borrow them (`find_index(id: NodeId)` → `find_index(&id)`).
    if let Some(sig) = signature {
        let pidx = sig.arg_param_index(arg_index);
        let codegen_confirmed_owned = sig
            .emitted_rust_ref_params
            .as_ref()
            .and_then(|flags| flags.get(pidx))
            .copied()
            == Some(false)
            && crate::codegen::rust::signature_promotion::emitted_owned_arg_contract(sig, pidx);
        if codegen_confirmed_owned
            && !crate::codegen::rust::signature_promotion::signature_is_wj_std_stub_or_runtime_qualified(
                sig,
            )
        {
            return false;
        }
    }
    // Runtime/stdlib scanner baseline wins over layered WJ stubs — including stubs that
    // codegen-confirmed owned emission when analyzing `std/json.wj`
    // (`is_array(value: Value) { false }` → `emitted_rust_ref_params=[false]`).
    // The real Rust API still takes `&Value`; multipass must auto-borrow.
    if let Some(baseline) = super::runtime_signatures::runtime_signature(callee_name) {
        if runtime_std_module_arg_needs_rust_borrow(baseline, arg_index) {
            // Bare user APIs with a different payload shape (`join(string, string)` vs
            // `strings::join(Vec, str)`) must not inherit the runtime baseline borrow.
            let user_shape_blocks = |sig: &crate::analyzer::FunctionSignature| {
                !crate::codegen::rust::signature_promotion::signature_param_shapes_compatible(
                    sig, baseline,
                ) && !crate::codegen::rust::signature_promotion::signature_is_wj_std_stub_or_runtime_qualified(
                    sig,
                )
            };
            if !callee_name.contains("::")
                && (signature.is_some_and(user_shape_blocks)
                    || registry
                        .get_signature(callee_name)
                        .is_some_and(user_shape_blocks))
            {
                return false;
            }
            return true;
        }
    }

    // Defining-module codegen-confirmed owned emission beats stale Borrowed stubs
    // for *user* free-fns not covered by the runtime baseline (`build_html`).
    if let Some(sig) = signature {
        let pidx = sig.arg_param_index(arg_index);
        let codegen_confirmed_non_shared_ref = sig
            .emitted_rust_ref_params
            .as_ref()
            .and_then(|flags| flags.get(pidx))
            .copied()
            == Some(false);
        if codegen_confirmed_non_shared_ref
            && crate::codegen::rust::signature_promotion::emitted_owned_arg_contract(sig, pidx)
        {
            return false;
        }
        if codegen_confirmed_non_shared_ref
            && crate::codegen::rust::call_signature_resolution::formal_is_plain_windjammer_string(
                sig, pidx,
            )
        {
            return false;
        }
    }
    // Closure-trait formals (Owned FnOnce/…) never need auto-borrow — handled above.
    if signature.is_some_and(|sig| runtime_std_module_arg_needs_rust_borrow(sig, arg_index)) {
        return true;
    }
    if let Some(reg_sig) = registry.get_signature(callee_name) {
        let already_checked = signature.is_some_and(|s| std::ptr::eq(s, reg_sig));
        if !already_checked && runtime_std_module_arg_needs_rust_borrow(reg_sig, arg_index) {
            return true;
        }
    }
    if let Some(baseline) = registry.get_fallback_signature(callee_name) {
        if runtime_std_module_arg_needs_rust_borrow(baseline, arg_index) {
            return true;
        }
    }
    false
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

/// Extract `Vec` from `Vec::push` for call-site qualification when local type inference failed.
pub fn receiver_type_from_qualified_sig(sig: &FunctionSignature) -> Option<&str> {
    sig.name.rsplit_once("::").map(|(rt, _)| rt)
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

/// Resolve the runtime std module for call-site borrow decisions.
pub fn resolve_runtime_std_module<'a>(
    callee_module: &'a str,
    receiver_type: Option<&str>,
) -> &'a str {
    if is_runtime_std_module(callee_module) {
        return callee_module;
    }
    if let Some(tn) = receiver_type {
        if let Some(m) = runtime_std_module_for_type(tn) {
            return m;
        }
    }
    callee_module
}

/// Whether a runtime-std call argument needs `&` inserted at the Rust call site.
///
/// Driven by scanned `param_ownership` / resolved signatures — never by module-name lists.
pub fn runtime_std_call_arg_needs_auto_borrow(
    module: &str,
    _method: &str,
    signature: Option<&crate::analyzer::FunctionSignature>,
    arg_index: usize,
    inferred_type: Option<&crate::parser::Type>,
    arg_expr: &crate::parser::Expression,
    receiver_type: Option<&str>,
) -> bool {
    use crate::analyzer::OwnershipMode;
    use crate::parser::Expression;

    if !matches!(
        arg_expr,
        Expression::Identifier { .. } | Expression::FieldAccess { .. }
    ) {
        return false;
    }

    let module = resolve_runtime_std_module(module, receiver_type);

    if signature.is_some_and(|sig| runtime_wj_owned_rust_borrowed_param(sig, arg_index)) {
        return true;
    }

    let param_idx = signature.map(|s| s.arg_param_index(arg_index));
    if let Some(ownership) =
        param_idx.and_then(|idx| signature.and_then(|s| s.param_ownership.get(idx).copied()))
    {
        if matches!(
            ownership,
            OwnershipMode::Borrowed | OwnershipMode::MutBorrowed
        ) && is_runtime_std_module(module)
        {
            return true;
        }
    }

    // Fail closed without a Borrowed formal: do not guess from module name + text type.
    let _ = inferred_type;
    false
}

/// Signature-driven: string literals must stay bare (`&str`) at this runtime/stdlib formal.
///
/// Does **not** apply to `&String` (`@string_ref`) — those need `&"lit".to_string()`.
pub fn runtime_or_str_ref_formal_skips_literal_owned(
    sig: Option<&crate::analyzer::FunctionSignature>,
    arg_index: usize,
) -> bool {
    let Some(sig) = sig else {
        return false;
    };
    let pidx = sig.arg_param_index(arg_index);
    // Owned `String` formals must never skip `.to_string()`, even with stale Borrowed.
    if crate::codegen::rust::signature_promotion::emitted_owned_arg_contract(sig, pidx) {
        return false;
    }
    // `&String` is a shared ref but still needs owned-literal conversion.
    if sig.string_ref_string_formal_for_arg(arg_index)
        || sig
            .param_types
            .get(pidx)
            .is_some_and(crate::codegen::rust::string_utilities::param_is_rust_string_ref)
        || sig
            .formal_param_type(pidx)
            .is_some_and(crate::codegen::rust::string_utilities::param_is_rust_string_ref)
    {
        return false;
    }
    if sig
        .param_types
        .get(pidx)
        .is_some_and(crate::codegen::rust::string_utilities::param_is_owned_string_type)
        && !crate::ir::emission_contract::callee_emits_shared_rust_ref_param(sig, pidx)
    {
        return false;
    }
    runtime_wj_owned_rust_borrowed_param(sig, arg_index)
        || method_arg_expects_rust_str_ref_from_sig(sig, arg_index)
        || (crate::ir::emission_contract::callee_emits_shared_rust_ref_param(sig, pidx)
            && !sig
                .param_types
                .get(pidx)
                .is_some_and(crate::codegen::rust::string_utilities::param_is_rust_string_ref))
}
