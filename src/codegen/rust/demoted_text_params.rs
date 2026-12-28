//! Demoted text parameters: WJ `string` formals that lower to Rust `&str`, and the call-site clone rewrite for them.

/// WJ `string` formal lowered to Rust `&str` at emit (demotion / str-ref optimization).
pub fn demoted_wj_text_param_emits_rust_str_ref_extended(
    name: &str,
    emitted_rust_ref_formals: &std::collections::HashSet<String>,
    str_ref_optimized_params: Option<&std::collections::HashSet<String>>,
    inferred_borrowed_params: Option<&std::collections::HashSet<String>>,
    function_params: &[crate::parser::Parameter<'_>],
) -> bool {
    let is_string_type = function_params
        .iter()
        .any(|p| p.name == name && crate::codegen::rust::types::is_windjammer_text_type(&p.type_));
    if !is_string_type {
        return false;
    }
    emitted_rust_ref_formals.contains(name)
        || str_ref_optimized_params.is_some_and(|s| s.contains(name))
        || inferred_borrowed_params.is_some_and(|s| s.contains(name))
}

/// Tuple/push call args: `{param}.clone()` → `{param}.to_string()` for demoted text formals.
pub fn rewrite_demoted_text_param_str_clones_in_rust_expr(
    expr_str: &mut String,
    emitted_rust_ref_formals: &std::collections::HashSet<String>,
    str_ref_optimized_params: &std::collections::HashSet<String>,
    inferred_borrowed_params: &std::collections::HashSet<String>,
    function_params: &[crate::parser::Parameter<'_>],
) {
    for p in function_params {
        if !crate::codegen::rust::types::is_windjammer_text_type(&p.type_) {
            continue;
        }
        if !demoted_wj_text_param_emits_rust_str_ref_extended(
            p.name.as_str(),
            emitted_rust_ref_formals,
            Some(str_ref_optimized_params),
            Some(inferred_borrowed_params),
            function_params,
        ) {
            continue;
        }
        *expr_str = crate::codegen::rust::expression_utilities::replace_whole_binding(
            expr_str,
            &format!("{}.clone()", p.name),
            &format!("{}.to_string()", p.name),
        );
    }
}
