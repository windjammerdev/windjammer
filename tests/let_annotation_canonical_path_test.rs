#![cfg(not(any(
    feature = "parser_tests",
    feature = "analyzer_tests",
    feature = "codegen_tests",
    feature = "interpreter_tests",
    feature = "conformance_tests",
    feature = "integration_tests",
)))]

//! An inferred `let` annotation that names a user type must resolve the way the type's declaration does: it is
//! spelled by the declaring module's canonical path (`crate::a::w::Weight`), or omitted so Rust infers it. It is
//! never the bare name, which the emitting module may not import, or may bind to a different declaration.

#[path = "common/test_utils.rs"]
mod test_utils;

const A_MOD: &str = "pub mod w\n";

const A_W: &str = r##"
pub struct Weight {
    pub b0: int,
    pub w0: float,
}

pub fn make_weights() -> Vec<Weight> {
    let mut out: Vec<Weight> = []
    out.push(Weight { b0: 0, w0: 1.0 })
    out
}

pub fn make_nested() -> Vec<Option<Weight>> {
    let mut out: Vec<Option<Weight>> = []
    out.push(Some(Weight { b0: 1, w0: 2.0 }))
    out
}
"##;

/// A second, unrelated `Weight`: a bare-name spelling or a `use` of the first would be wrong here.
const B_MOD: &str = r##"
pub struct Weight {
    pub k: int,
}
"##;

fn main_rs(files: &[(&str, &str)]) -> String {
    let outputs = test_utils::compile_project(files);
    outputs
        .get("main.rs")
        .unwrap_or_else(|| panic!("no main.rs in {:?}", outputs.keys().collect::<Vec<_>>()))
        .clone()
}

/// Every `let <name>: <annotation> =` line of `rust` for `name`.
fn let_lines<'a>(rust: &'a str, name: &str) -> Vec<&'a str> {
    let prefix = format!("let {name}:");
    rust.lines().map(str::trim).filter(|l| l.starts_with(&prefix)).collect()
}

#[test]
fn inferred_let_annotation_does_not_name_an_unimported_type() {
    let main = r##"
use crate::a::w::make_weights

fn main() {
    let ws = make_weights()
    println("${ws.len()}")
}
"##;
    let rust = main_rs(&[("a/mod.wj", A_MOD), ("a/w.wj", A_W), ("main.wj", main)]);
    assert!(
        !rust.contains("Vec<Weight>"),
        "main.rs spells an unimported `Weight` in an annotation:\n{rust}"
    );
    for line in let_lines(&rust, "ws") {
        assert!(
            line.contains("crate::a::w::Weight"),
            "an annotation that is emitted must be the canonical path:\n{line}"
        );
    }
}

#[test]
fn inferred_let_annotation_is_the_declaring_modules_type_not_a_same_named_one() {
    // `main` binds the bare name `Weight` to `b::Weight`; `make_weights` returns `a::w::Weight`.
    let main = r##"
use crate::a::w::make_weights
use crate::b::Weight

fn main() {
    let ws = make_weights()
    let mine = Weight { k: 3 }
    println("${ws.len()} ${mine.k}")
}
"##;
    let rust = main_rs(&[("a/mod.wj", A_MOD), ("a/w.wj", A_W), ("b.wj", B_MOD), ("main.wj", main)]);
    assert!(
        !rust.contains("Vec<Weight>"),
        "`Vec<Weight>` in main.rs names b::Weight, but make_weights returns a::w::Weight:\n{rust}"
    );
    for line in let_lines(&rust, "ws") {
        assert!(
            line.contains("crate::a::w::Weight"),
            "an annotation that is emitted must be the canonical path:\n{line}"
        );
    }
}

#[test]
fn inferred_let_annotation_qualifies_through_generics() {
    let main = r##"
use crate::a::w::make_nested
use crate::b::Weight

fn main() {
    let ws = make_nested()
    let mine = Weight { k: 3 }
    println("${ws.len()} ${mine.k}")
}
"##;
    let rust = main_rs(&[("a/mod.wj", A_MOD), ("a/w.wj", A_W), ("b.wj", B_MOD), ("main.wj", main)]);
    assert!(
        !rust.contains("Option<Weight>"),
        "a bare `Weight` inside a generic annotation in main.rs:\n{rust}"
    );
    for line in let_lines(&rust, "ws") {
        assert!(
            line.contains("Option<crate::a::w::Weight>"),
            "an annotation that is emitted must qualify the type inside its generics:\n{line}"
        );
    }
}
