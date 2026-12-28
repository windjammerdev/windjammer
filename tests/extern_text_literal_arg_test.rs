#![cfg(not(any(
    feature = "parser_tests",
    feature = "analyzer_tests",
    feature = "codegen_tests",
    feature = "interpreter_tests",
    feature = "conformance_tests",
    feature = "integration_tests",
)))]

//! A text literal passed to an `extern fn` keeps its `string_to_ffi(..)` conversion: the generated declaration takes an
//! `FfiString`, so the literal is not peeled to a bare `&str` the way it is for an ordinary callee.

#[path = "common/test_utils.rs"]
mod test_utils;

#[test]
fn extern_fn_text_literals_keep_the_ffi_conversion() {
    let source = r#"
extern fn draw_label(text: string, id: i32) -> i32
extern fn tag_pair(a: string, b: string) -> i32

pub fn show() -> i32 {
    draw_label("hello", 1) + tag_pair("left", "right")
}
"#;
    let generated = test_utils::compile_single(source);
    for lit in ["hello", "left", "right"] {
        assert!(
            generated.contains(&format!("string_to_ffi(\"{lit}\".to_string())")),
            "extern text literal `{lit}` must keep string_to_ffi. Got:\n{generated}"
        );
    }
}
