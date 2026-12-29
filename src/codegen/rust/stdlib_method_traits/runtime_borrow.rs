//! Borrow contracts of runtime std calls: when the scanned Rust signature borrows an argument the Windjammer formal passes owned.

use super::arg_borrowing::method_arg_expects_rust_str_ref_from_sig;
use super::std_imports::{
    callee_path_is_runtime_std, is_runtime_std_module, resolve_runtime_std_module,
    runtime_std_module_for_type,
};
use super::type_predicates::formal_is_rust_closure_trait;
use crate::analyzer::OwnershipMode;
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
    if let Some(baseline) = super::super::runtime_signatures::runtime_signature(callee_name) {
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

/// `Connection` / `&Connection` — scanned impl type that lives in a runtime module.
pub fn type_is_runtime_asref_receiver(ty: &Type) -> bool {
    let bare = match ty {
        Type::Reference(inner) | Type::MutableReference(inner) => inner.as_ref(),
        other => other,
    };
    match bare {
        Type::Custom(tn) => runtime_std_module_for_type(tn).is_some(),
        _ => false,
    }
}
