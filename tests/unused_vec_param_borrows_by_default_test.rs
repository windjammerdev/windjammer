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
    feature = "codegen_tests",
))]

//! OWN-VEC-UNUSED (docs/spec/inference.md): the owner chose that unused `Vec` parameters borrow by default; owned
//! is declared (std stub source or `extern`). A user `Vec` parameter the body never reads, or only discards, is
//! `&Vec<T>`, and a caller that keeps using its vector does not clone it.
//!
//! Fails on the old code because the `type_is_vec_container` branch at the end of `infer_parameter_ownership`
//! (src/analyzer/parameter_analysis.rs, "Completely unused Vec formals keep source Owned") returned `Owned` for a
//! never-read or discard-only `Vec` formal: the formal was `items: Vec<i64>` and the second call below was
//! emitted as `tally(nums.clone())`.

#[path = "common/integration_test_helpers.rs"]
mod integration_test_helpers;

use integration_test_helpers::MultiFileTest;

#[test]
fn unused_user_vec_param_borrows_and_caller_does_not_clone() {
    let mut test = MultiFileTest::new();
    test.add_file(
        "lib.wj",
        r#"
pub fn tally(items: Vec<i64>) -> i64 {
    0
}

pub fn drop_it(items: Vec<i64>) {
    let _ = items
}

pub fn run() -> i64 {
    let nums = vec![1, 2, 3]
    let a = tally(nums)
    let b = tally(nums)
    drop_it(nums)
    drop_it(nums)
    a + b
}
"#,
    );
    let map = test.compile().expect("compile");
    let rs = map.get("lib.rs").expect("lib.rs").clone();
    assert!(rs.contains("items: &Vec<i64>"), "unused Vec formal borrows:\n{rs}");
    assert!(!rs.contains("items: Vec<i64>"), "no owned Vec formal:\n{rs}");
    assert!(rs.contains("tally(&nums)"), "caller passes a reference:\n{rs}");
    assert!(!rs.contains("nums.clone()"), "caller must not clone:\n{rs}");
    test.cargo_check().expect("cargo-check");
}
