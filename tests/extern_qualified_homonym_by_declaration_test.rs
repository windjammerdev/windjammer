#![cfg(not(any(
    feature = "parser_tests",
    feature = "analyzer_tests",
    feature = "codegen_tests",
    feature = "interpreter_tests",
    feature = "conformance_tests",
    feature = "integration_tests",
)))]

//! Two modules each declare `draw_label`, one an `extern fn` and one an ordinary function. A module-qualified
//! call is extern exactly when the declaration at its own `mod::fn` key is: a bare or other-module homonym never
//! votes.

#[path = "common/test_utils.rs"]
mod test_utils;

use windjammer::analyzer::{FunctionSignature, OwnershipMode, SignatureRegistry};
use windjammer::parser::ast::Type;

fn text_fn_sig(is_extern: bool) -> FunctionSignature {
    FunctionSignature {
        name: "draw_label".to_string(),
        param_types: vec![Type::Reference(Box::new(Type::Custom("str".into())))],
        formal_param_types: vec![Type::String],
        param_ownership: vec![OwnershipMode::Borrowed],
        return_type: Some(Type::Int32),
        return_ownership: OwnershipMode::Owned,
        has_self_receiver: false,
        is_extern,
        emitted_rust_ref_params: None,
        string_ref_string_formal_params: None,
        field_extract_params: None,
        forwarding_borrow_params: None,
    }
}

/// Only the bare key `draw_label` (an extern elsewhere) is registered; `render::draw_label` has no declaration of
/// its own key. The bare extern must not make the qualified call extern. Without the fix the bare key votes and the
/// call is wrapped in `unsafe`.
#[test]
fn a_qualified_call_is_not_extern_because_a_bare_homonym_is() {
    let mut sigs = SignatureRegistry::new();
    sigs.add_function("draw_label".to_string(), text_fn_sig(true));
    let generated = test_utils::compile_with_external_sigs(
        "pub fn show() -> i32 {\n    render::draw_label(\"from_render\")\n}\n",
        &sigs,
    );
    assert!(
        !generated.contains("unsafe") && !generated.contains("string_to_ffi"),
        "render::draw_label has no extern declaration. Got:\n{generated}"
    );
}

const FFI_FILE: &str = "extern fn draw_label(text: string) -> i32\n";
const RENDER_FILE: &str = "pub fn draw_label(text: string) -> i32 {\n    text.len() as i32\n}\n";
const MAIN_FILE: &str = r#"pub mod ffi
pub mod render

pub fn show_extern() -> i32 {
    ffi::draw_label("from_ffi")
}

pub fn show_plain() -> i32 {
    render::draw_label("from_render")
}
"#;

/// Two sibling file modules declare `draw_label`, one extern. The main file is resolved on its own, so neither
/// call has a resolver path; each is decided by its own `mod::fn` key, in both directions.
#[test]
fn sibling_file_modules_decide_each_qualified_call_by_their_own_declaration() {
    let out = test_utils::compile_project(&[
        ("main.wj", MAIN_FILE),
        ("ffi.wj", FFI_FILE),
        ("render.wj", RENDER_FILE),
    ]);
    let main = out
        .get("main.rs")
        .unwrap_or_else(|| panic!("main.rs missing: {:?}", out.keys().collect::<Vec<_>>()));
    assert!(
        main.contains("string_to_ffi(\"from_ffi\".to_string())"),
        "ffi::draw_label is extern and keeps string_to_ffi. Got:\n{main}"
    );
    assert!(
        !main.contains("string_to_ffi(\"from_render\"") && !main.contains("unsafe { render::"),
        "render::draw_label is an ordinary fn: a plain call. Got:\n{main}"
    );
}
