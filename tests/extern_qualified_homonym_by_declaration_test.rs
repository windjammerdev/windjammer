#![cfg(not(any(
    feature = "parser_tests",
    feature = "analyzer_tests",
    feature = "codegen_tests",
    feature = "interpreter_tests",
    feature = "conformance_tests",
    feature = "integration_tests",
)))]

//! Two modules each declare `draw_label`, one an `extern fn` and one an ordinary function. A qualified call
//! is extern exactly when the declaration it names is: the same-named function of the other module never votes.

#[path = "common/test_utils.rs"]
mod test_utils;

const TWO_MODULES: &str = r#"
mod ffi {
    extern fn draw_label(text: string) -> i32
}

mod render {
    pub fn draw_label(text: string) -> i32 {
        text.len() as i32
    }
}

pub fn show_extern() -> i32 {
    ffi::draw_label("from_ffi")
}

pub fn show_plain() -> i32 {
    render::draw_label("from_render")
}
"#;

#[test]
fn a_qualified_extern_call_keeps_its_ffi_conversion_beside_a_plain_homonym() {
    let generated = test_utils::compile_single(TWO_MODULES);
    assert!(
        generated.contains("string_to_ffi(\"from_ffi\".to_string())"),
        "ffi::draw_label is extern and keeps string_to_ffi. Got:\n{generated}"
    );
}

#[test]
fn a_qualified_plain_call_gets_no_ffi_conversion_beside_an_extern_homonym() {
    let generated = test_utils::compile_single(TWO_MODULES);
    assert!(
        !generated.contains("string_to_ffi(\"from_render\""),
        "render::draw_label is an ordinary fn: no FFI conversion. Got:\n{generated}"
    );
}
