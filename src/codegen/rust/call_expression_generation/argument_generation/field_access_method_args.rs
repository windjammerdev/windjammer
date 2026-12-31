//! Method-style argument strings when dispatch is through `Call(FieldAccess)`.

use crate::parser::*;

use super::super::super::{expression_utilities, CodeGenerator};

/// Callee key for IR call-site coercion on `Call(FieldAccess)` dispatch.
///
/// Must not invent `local_var::method` from lowercase identifiers — that falsely
/// trips module-boundary fail-closed (`missing boundary signature for after::find`).
/// Delegate to the shared Type/module-qualified helper used by MethodCall lowering.
fn module_qualified_call_name(
    type_name: Option<&str>,
    call_method: &str,
    call_obj: &Expression,
    is_imported_runtime_std_module: impl Fn(&str) -> bool,
) -> String {
    crate::codegen::rust::stdlib_method_traits::module_qualified_method_name(
        type_name,
        call_obj,
        call_method,
        is_imported_runtime_std_module,
    )
}

/// `self.field` behind `&self`/`&mut self` into an owned formal must `.clone()`. The formal is that of the call's own
/// signature, or of the std function the call names.
fn ensure_clone_borrowed_self_field_into_owned(
    gen: &CodeGenerator<'_>,
    coerced: &mut String,
    arg: &Expression<'_>,
    signature: Option<&crate::analyzer::FunctionSignature>,
    arg_index: usize,
    qualified_name: &str,
) {
    if !matches!(
        arg,
        Expression::FieldAccess { .. } | Expression::Index { .. }
    ) {
        return;
    }
    if coerced.ends_with(".clone()") || coerced.ends_with(".to_owned()") {
        return;
    }
    if gen.expression_is_copy(arg) {
        return;
    }
    if !gen.field_access_root_is_behind_reference(arg) {
        return;
    }
    let owned_slot = [signature, gen.std_callee(qualified_name).declared]
        .into_iter()
        .flatten()
        .any(|sig| {
            crate::codegen::rust::signature_promotion::emitted_owned_arg_contract(
                sig,
                sig.arg_param_index(arg_index),
            )
        });
    if !owned_slot {
        return;
    }
    let base = if coerced.starts_with('&') && !coerced.starts_with("&mut ") {
        coerced[1..].to_string()
    } else {
        coerced.clone()
    };
    *coerced = format!("{base}.clone()");
}

/// The signature of a method-style call with what the modules that define it recorded while they were emitted.
fn refreshed_signature(
    gen: &CodeGenerator<'_>,
    sig: &crate::analyzer::FunctionSignature,
    call_method: &str,
    type_name: Option<&str>,
) -> crate::analyzer::FunctionSignature {
    let mut refreshed = sig.clone();
    let mut keys: Vec<String> = Vec::new();
    if let Some(tn) = type_name {
        keys.push(format!("{tn}::{call_method}"));
    }
    if !refreshed.name.is_empty() {
        keys.push(refreshed.name.clone());
    }
    if keys.is_empty() {
        keys.push(call_method.to_string());
    }
    crate::codegen::rust::signature_promotion::merge_registry_codegen_refresh_if_present(
        &mut refreshed,
        &gen.signature_registry,
        &keys,
    );
    if let Some(global) = gen.global_signature_registry.as_ref() {
        crate::codegen::rust::signature_promotion::merge_registry_codegen_refresh_if_present(
            &mut refreshed,
            global,
            &keys,
        );
    }
    refreshed
}

/// The argument strings of `call_obj.call_method(arguments)`. `signature` is the callee the caller resolved. A call it
/// could not resolve has none: its arguments are not fitted to the function of another type or module that happens to
/// have the same name.
pub(in crate::codegen::rust) fn field_access_method_args<'ast>(
    gen: &mut CodeGenerator<'ast>,
    signature: Option<&crate::analyzer::FunctionSignature>,
    call_method: &str,
    type_name: Option<&str>,
    call_obj: &Expression<'ast>,
    arguments: &[(Option<String>, &'ast Expression<'ast>)],
) -> Vec<String> {
    let refreshed = signature.map(|sig| refreshed_signature(gen, sig, call_method, type_name));
    let sig = refreshed.as_ref();
    let qualified_name = module_qualified_call_name(type_name, call_method, call_obj, |name| {
        gen.is_imported_runtime_std_module(name)
    });
    arguments
        .iter()
        .enumerate()
        .map(|(i, (_label, arg))| {
            let arg_to_generate =
                expression_utilities::strip_unary_ref_for_collection_key_arg(i, arg, sig, type_name);
            let scope = gen.arg_gen_scope();
            let mut arg_str = gen.generate_expression(arg_to_generate);
            gen.restore_arg_gen_scope(scope);
            arg_str = gen.peel_copy_ref_match_binding_for_value(arg_to_generate, &arg_str);
            if !gen.ir_cutover.call_sites {
                return arg_str;
            }

            let coerced = gen.apply_ir_call_site_coercion(
                &gen.signature_registry,
                &qualified_name,
                i,
                arg_to_generate,
                &arg_str,
                sig,
                type_name,
                Some(arguments.len()),
            );
            debug_assert!(
                coerced.is_some(),
                "IR call-site coercion must be total when call_sites is on ({qualified_name})"
            );
            let effective_sig = sig.map(|sig| {
                type_name
                    .and_then(|tn| {
                        gen.resolve_method_function_signature(tn, call_method, arguments.len())
                    })
                    .unwrap_or_else(|| sig.clone())
            });
            let reconcile = coerced.is_some();
            let mut coerced = coerced.unwrap_or(arg_str);
            if let Some(sig) = effective_sig.as_ref().filter(|_| reconcile) {
                gen.reconcile_post_ir_mut_borrow_and_owned_peel(
                    &mut coerced,
                    arg_to_generate,
                    &qualified_name,
                    i,
                    sig,
                    &gen.signature_registry,
                    type_name,
                    Some(call_obj),
                    Some(arguments.len()),
                    false,
                );
            }
            // Match scrutinees parse as `Call(FieldAccess)`, so the borrow of a collection key (`g.get(&key)`) that
            // `MethodCall` lowering adds is added here too.
            let key_sig = effective_sig
                .clone()
                .or_else(|| gen.std_map_key_signature_for_wrapper(call_method, type_name));
            if let Some(key_sig) = &key_sig {
                gen.finalize_post_ir_collection_key_arg(
                    &mut coerced,
                    arg_to_generate,
                    i,
                    call_method,
                    &qualified_name,
                    type_name,
                    key_sig,
                );
            }
            if !reconcile {
                return coerced;
            }
            if let Some(sig) = &effective_sig {
                crate::codegen::rust::call_site_borrow::reconcile_method_call_owned_copy_scalar_identifier_arg(
                    gen,
                    &mut coerced,
                    arg_to_generate,
                    sig,
                    i,
                    type_name,
                );
            }
            // `json.to_string(self.events)` is `Call(FieldAccess)`, not a free `json::to_string` call.
            ensure_clone_borrowed_self_field_into_owned(
                gen,
                &mut coerced,
                arg_to_generate,
                effective_sig.as_ref(),
                i,
                &qualified_name,
            );
            coerced
        })
        .collect()
}
