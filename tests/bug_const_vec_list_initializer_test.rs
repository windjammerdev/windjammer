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

//! A module-level `const COLORS: Vec<string> = ["red", "blue"]` used to compile to
//! `const COLORS: Vec<String> = true;` (the const-initializer generator had no arm for list
//! literals). A Rust `const` cannot own a heap list, so the declared list type now emits a lazily
//! initialized `static`, read transparently as a value at use sites.

#[path = "common/test_utils.rs"]
mod test_utils;

const PROGRAM: &str = r#"
const COLORS: Vec<string> = ["red", "blue"]

fn main() {
    for color in COLORS {
        println(color)
    }
}
"#;

#[test]
fn const_vec_list_initializer_emits_lazy_static() {
    let generated = test_utils::compile_single(PROGRAM);
    assert!(!generated.contains("= true;"), "list initializer became `true`:\n{generated}");
    assert!(
        generated.contains("static COLORS: std::sync::LazyLock<Vec<String>>"),
        "expected a LazyLock static for the list constant:\n{generated}"
    );
    assert!(generated.contains("vec!["), "initializer must be the list literal:\n{generated}");
    assert!(!generated.contains("const COLORS"), "a heap list cannot be a Rust const:\n{generated}");
}
