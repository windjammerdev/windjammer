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
    feature = "integration_tests",
))]

//! A call in an `if` condition does not clone an argument whose type is a type parameter with no `Clone`
//! bound: rustc rejects `.clone()` on such a value.

use std::fs;
use std::process::Command;
use tempfile::TempDir;

/// The Rust a library build of `source` generates (`lib.rs`).
fn generated(source: &str) -> String {
    let tmp = TempDir::new().expect("tempdir");
    let src = tmp.path().join("src");
    fs::create_dir_all(&src).unwrap();
    fs::write(src.join("lib.wj"), source).unwrap();
    let out = tmp.path().join("gen");
    let build = Command::new(env!("CARGO_BIN_EXE_wj"))
        .args([
            "build",
            src.to_str().unwrap(),
            "--output",
            out.to_str().unwrap(),
            "--library",
            "--no-cargo",
            "--module-file",
        ])
        .output()
        .expect("wj build");
    assert!(
        build.status.success(),
        "library build failed:\n{}\n{}",
        String::from_utf8_lossy(&build.stdout),
        String::from_utf8_lossy(&build.stderr)
    );
    fs::read_to_string(out.join("lib.rs")).expect("lib.rs")
}

const SAME: &str = "pub fn same<T: PartialEq>(a: T, b: T) -> bool {\n    a == b\n}\n";

#[test]
fn an_if_condition_call_does_not_clone_unbounded_type_parameter_arguments() {
    let rs = generated(&format!(
        "{SAME}\npub fn pick<T: PartialEq>(a: T, b: T) -> int {{\n    if same(a, b) {{ 1 }} else {{ 0 }}\n}}\n"
    ));
    assert!(rs.contains("if same(a, b) {"), "arguments were cloned:\n{rs}");
    assert!(!rs.contains("a.clone()"), "arguments were cloned:\n{rs}");
}

#[test]
fn a_negated_if_condition_call_does_not_clone_unbounded_type_parameter_arguments() {
    let rs = generated(&format!(
        "{SAME}\npub fn pick<T: PartialEq>(a: T, b: T) -> int {{\n    if !same(a, b) {{ 1 }} else {{ 0 }}\n}}\n"
    ));
    assert!(!rs.contains("a.clone()"), "arguments were cloned:\n{rs}");
}

/// The one assertion every shape shares: no argument is cloned, whatever helper writes the call.
fn assert_no_clone(rs: &str) {
    assert!(!rs.contains("a.clone()"), "arguments were cloned:\n{rs}");
    assert!(!rs.contains("b.clone()"), "arguments were cloned:\n{rs}");
}

#[test]
fn a_method_callee_in_an_if_condition_does_not_clone_unbounded_type_parameter_arguments() {
    let rs = generated(
        "pub struct Cmp {\n    pub n: int,\n}\n\nimpl Cmp {\n    pub fn eq_items<T: PartialEq>(self, a: T, b: T) -> bool {\n        a == b\n    }\n\n    pub fn pick<T: PartialEq>(self, a: T, b: T) -> int {\n        if self.eq_items(a, b) { 1 } else { 0 }\n    }\n}\n",
    );
    assert_no_clone(&rs);
}

#[test]
fn a_method_callee_in_a_while_condition_does_not_clone_unbounded_type_parameter_arguments() {
    let rs = generated(
        "pub struct Cmp {\n    pub n: int,\n}\n\nimpl Cmp {\n    pub fn eq_items<T: PartialEq>(self, a: T, b: T) -> bool {\n        a == b\n    }\n\n    pub fn spin<T: PartialEq>(self, a: T, b: T) -> int {\n        while self.eq_items(a, b) {\n            return 1\n        }\n        0\n    }\n}\n",
    );
    assert_no_clone(&rs);
}

#[test]
fn a_compound_if_condition_does_not_clone_unbounded_type_parameter_arguments() {
    let rs = generated(&format!(
        "{SAME}\npub fn pick<T: PartialEq>(a: T, b: T) -> int {{\n    if same(a, b) && true {{ 1 }} else {{ 0 }}\n}}\n"
    ));
    assert_no_clone(&rs);
}

#[test]
fn an_else_if_condition_does_not_clone_unbounded_type_parameter_arguments() {
    let rs = generated(&format!(
        "{SAME}\npub fn pick<T: PartialEq>(a: T, b: T) -> int {{\n    if false {{ 2 }} else if same(a, b) {{ 1 }} else {{ 0 }}\n}}\n"
    ));
    assert_no_clone(&rs);
}

#[test]
fn an_if_with_an_early_return_does_not_clone_unbounded_type_parameter_arguments() {
    let rs = generated(&format!(
        "{SAME}\npub fn pick<T: PartialEq>(a: T, b: T) -> int {{\n    if same(a, b) {{ return 1 }}\n    0\n}}\n"
    ));
    assert_no_clone(&rs);
}

/// The clone the branches need: the arguments are used again after the call, so they are cloned into it.
fn assert_cloned_into_same(rs: &str) {
    assert!(rs.contains("same(a.clone(), b.clone())"), "the arguments are used after the call and must be cloned:\n{rs}");
}

#[test]
fn a_type_parameter_with_an_explicit_clone_bound_is_still_cloned_in_an_if_condition() {
    let rs = generated(
        "pub fn same<T: PartialEq + Clone>(a: T, b: T) -> bool {\n    a == b\n}\n\npub fn pick<T: PartialEq + Clone>(a: T, b: T) -> T {\n    if same(a, b) { return a }\n    b\n}\n",
    );
    assert_cloned_into_same(&rs);
}

#[test]
fn a_type_parameter_whose_clone_bound_is_inferred_from_the_body_is_still_cloned_in_an_if_condition() {
    let rs = generated(
        "pub fn same<T: PartialEq + Clone>(a: T, b: T) -> bool {\n    a == b\n}\n\npub fn pick<T: PartialEq>(a: T, b: T) -> T {\n    if same(a, b) { return a.clone() }\n    b\n}\n",
    );
    assert_cloned_into_same(&rs);
}

#[test]
fn a_type_parameter_whose_bound_has_a_clone_supertrait_is_still_cloned_in_an_if_condition() {
    let rs = generated(
        "pub trait Item: Clone {\n}\n\npub fn same<T: PartialEq + Clone>(a: T, b: T) -> bool {\n    a == b\n}\n\npub fn pick<T: PartialEq + Item>(a: T, b: T) -> T {\n    if same(a, b) { return a }\n    b\n}\n",
    );
    assert_cloned_into_same(&rs);
}

#[test]
fn a_type_parameter_with_a_where_clone_bound_is_still_cloned_in_an_if_condition() {
    let rs = generated(
        "pub fn same<T: PartialEq + Clone>(a: T, b: T) -> bool {\n    a == b\n}\n\npub fn pick<T>(a: T, b: T) -> T where T: PartialEq + Clone {\n    if same(a, b) { return a }\n    b\n}\n",
    );
    assert_cloned_into_same(&rs);
}

#[test]
fn a_method_call_in_an_if_condition_does_not_clone_unbounded_type_parameter_arguments() {
    let rs = generated(
        "pub struct Cmp {}\n\nimpl Cmp {\n    pub fn eq_items<T: PartialEq>(self, a: T, b: T) -> bool {\n        a == b\n    }\n\n    pub fn pick<T: PartialEq>(self, a: T, b: T) -> int {\n        if self.eq_items(a, b) { 1 } else { 0 }\n    }\n}\n",
    );
    assert!(rs.contains("self.eq_items(a, b)"), "arguments were cloned:\n{rs}");
    assert!(!rs.contains("a.clone()") && !rs.contains("b.clone()"), "arguments were cloned:\n{rs}");
}
