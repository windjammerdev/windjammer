#![cfg(any(
    not(any(
        feature = "parser_tests",
        feature = "analyzer_tests",
        feature = "codegen_tests",
        feature = "interpreter_tests",
        feature = "conformance_tests",
        feature = "integration_tests",
    )),
    feature = "codegen_tests",
))]

//! A local declared `usize` needs the call-site cast when it is passed to an `int` (i64) formal, exactly as
//! `f(raw.len())` gets one. A local with no declared type that only goes to an `int` formal is an `int` itself: the
//! length is cast once, where the local is bound. A local that already is an `int` is passed as is.

#[path = "common/test_utils.rs"]
mod test_utils;

#[test]
fn usize_local_passed_to_int_formal_is_cast() {
    let source = r#"
fn show(n: int) -> int {
    n + 1
}

pub fn measure(text: string) -> int {
    let raw = text + ""
    let count: usize = raw.len()
    show(count)
}
"#;
    let rust = test_utils::compile_single(source);
    assert!(
        rust.contains("show(count as i64)"),
        "usize local must be cast to the i64 formal:\n{rust}"
    );
    assert!(
        test_utils::verify_rust_compiles(&rust).is_ok(),
        "must rustc:\n{rust}"
    );
}

#[test]
fn length_bound_to_a_local_for_an_int_formal_is_cast_once() {
    let source = r#"
fn show(n: int) -> int {
    n + 1
}

pub fn measure(text: string) -> int {
    let raw = text + ""
    let count = raw.len()
    show(count)
}
"#;
    let rust = test_utils::compile_single(source);
    assert!(
        rust.contains("let count = (raw.len() as i64);") && rust.contains("show(count)"),
        "the length must be cast where the local is bound, and only there:\n{rust}"
    );
    assert!(
        test_utils::verify_rust_compiles(&rust).is_ok(),
        "must rustc:\n{rust}"
    );
}

#[test]
fn int_local_passed_to_int_formal_is_not_cast() {
    let source = r#"
fn show(n: int) -> int {
    n + 1
}

pub fn measure(a: int) -> int {
    let doubled = a * 2
    show(doubled)
}
"#;
    let rust = test_utils::compile_single(source);
    assert!(
        rust.contains("show(doubled)"),
        "an int local needs no cast:\n{rust}"
    );
    assert!(
        test_utils::verify_rust_compiles(&rust).is_ok(),
        "must rustc:\n{rust}"
    );
}
