#![cfg(any(
    not(any(
        feature = "parser_tests",
        feature = "analyzer_tests",
        feature = "codegen_tests",
        feature = "interpreter_tests",
        feature = "conformance_tests",
        feature = "integration_tests",
    )),
    feature = "integration_tests",
))]

//! Regression: `x + (y + z)` and `x * (y * z)` must keep the parentheses in the
//! emitted Rust. Float `+` and `*` are not associative, so dropping them makes
//! compiled results differ from the interpreter
//! (`add_right(16777216f32, 1, 1)` is 16777218 interpreted, 16777216 compiled).

#[path = "common/integration_test_helpers.rs"]
mod integration_test_helpers;

use integration_test_helpers::MultiFileTest;

fn compile_mod(src: &str) -> String {
    let mut test = MultiFileTest::new();
    test.add_file("mod.wj", src);
    let map = test.compile().expect("fixture must transpile");
    map.get("mod.rs")
        .unwrap_or_else(|| panic!("mod.rs missing; keys={:?}", map.keys().collect::<Vec<_>>()))
        .clone()
}

fn squash(s: &str) -> String {
    s.split_whitespace().collect()
}

#[test]
fn f32_add_right_nesting_must_keep_parens() {
    let body = compile_mod(
        r#"
pub fn add_right(x: f32, y: f32, z: f32) -> f32 {
    x + (y + z)
}
"#,
    );
    assert!(
        squash(&body).contains("x+(y+z)"),
        "x + (y + z) must keep its parentheses; got:\n{body}"
    );
}

#[test]
fn f32_mul_right_nesting_must_keep_parens() {
    let body = compile_mod(
        r#"
pub fn mul_right(x: f32, y: f32, z: f32) -> f32 {
    x * (y * z)
}
"#,
    );
    assert!(
        squash(&body).contains("x*(y*z)"),
        "x * (y * z) must keep its parentheses; got:\n{body}"
    );
}
