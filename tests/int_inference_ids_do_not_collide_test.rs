#![cfg(any(
    not(any(
        feature = "parser_tests",
        feature = "analyzer_tests",
        feature = "codegen_tests",
        feature = "interpreter_tests",
        feature = "conformance_tests",
        feature = "integration_tests",
    )),
    feature = "analyzer_tests",
))]

//! Every expression has its own integer-inference id. The parser locates a node at the token after it, so a Binary and
//! the identifier that ends its right operand share a line and column: in `(a < b)` both sit at the `)`. The ids were
//! keyed by (file, line, col) alone, so the comparison and `b` shared one: `(a < b) == (c < d)` with `a, b: u32` and
//! `c, d: u64` unified `b` with `d` and failed `wj check` with a numeric type conflict, and so did
//! `assert_eq(a < b, c < d)`. Both are valid Rust.
//!
//! The key now also counts the nested expressions that end at the same token, which names one node. Operators whose
//! value has an operand's type (a shift: its left operand; arithmetic: its operands; a unary operator: its operand)
//! share that operand's id by rule, decided by the shape of the AST.
//!
//! Programs run in both engines; the interpreter refuses a program `wj check` rejects, so both go red together.

use std::process::Command;
use tempfile::TempDir;
use windjammer::{lexer, parser, type_inference};

const WJ: &str = env!("CARGO_BIN_EXE_wj");

fn run(source: &str, engine: &str) -> String {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("main.wj");
    std::fs::write(&file, source).unwrap();
    let out = Command::new(WJ)
        .args(["run", engine, "--no-lint"])
        .arg(&file)
        .current_dir(dir.path())
        .output()
        .expect("wj runs");
    assert!(
        out.status.success(),
        "{engine}:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).to_string()
}

fn assert_both_engines_print(source: &str, expected: &str) {
    for engine in ["--interpret", "--compiled"] {
        assert_eq!(run(source, engine), expected, "{engine}\n{source}");
    }
}

/// The integer inference alone accepts `source` and gives the literal `number` (it occurs once) the width `width`.
fn assert_literal_width(source: &str, number: &str, width: &str) {
    let tokens = lexer::Lexer::new(source).tokenize_with_locations();
    let mut parser =
        parser::Parser::new_with_source(tokens, "test.wj".to_string(), source.to_string());
    let program = parser.parse().expect("parses");
    let mut inference = type_inference::IntInference::new();
    inference.infer_program(&program);
    assert!(inference.errors.is_empty(), "{:?}", inference.errors);
    let at = source.find(number).expect("the literal is in the program");
    let line = source[..at].matches('\n').count() + 1;
    let col = at - source[..at].rfind('\n').map_or(0, |newline| newline + 1) + 1;
    // A literal is a leaf: nothing nested in it ends at its token, so its depth is 0.
    let found: Vec<&str> = inference
        .inferred_types
        .iter()
        .filter(|(id, _)| (id.line, id.col, id.depth) == (line, col, 0))
        .map(|(_, ty)| ty.rust_suffix())
        .collect();
    assert_eq!(found, [width], "`{number}` at {line}:{col} of:\n{source}");
}

/// Two comparisons of different widths compared with `==`.
/// Mutants: make `trailing_depth` return 0 for every node (the comparison and `b` share an id again); or add the
/// comparison operators to the arithmetic arm of `int_class_expr` (a comparison joins its right operand's class).
#[test]
fn comparisons_of_different_widths_compare() {
    assert_both_engines_print(
        r#"
fn main() {
    let a: u32 = 1
    let b: u32 = 2
    let c: u64 = 4
    let d: u64 = 3
    let same = (a < b) == (c < d)
    let differ = (a < b) != (c < d)
    println("${same} ${differ}")
}
"#,
        "false true\n",
    );
}

/// `assert_eq` of two comparisons of different widths.
/// Mutants: as for `comparisons_of_different_widths_compare`.
#[test]
fn assert_eq_of_comparisons_of_different_widths() {
    assert_both_engines_print(
        r#"
fn main() {
    let a: u32 = 1
    let b: u32 = 2
    let c: u64 = 3
    let d: u64 = 4
    assert_eq(a < b, c < d)
    println("ok")
}
"#,
        "ok\n",
    );
}

/// Nested arithmetic under an expected type: the annotation reaches the literal that ends the outer product.
/// Mutant: delete the arithmetic arm of `int_class_expr` (`*` gets a class of its own, so the `let`'s u64 stops at the
/// product and `9` falls back to the default width).
#[test]
fn nested_arithmetic_takes_the_expected_type() {
    assert_literal_width(
        r#"
fn f() -> u64 {
    let x: u64 = (2 + 3) * 9
    x
}
"#,
        "9",
        "u64",
    );
    assert_both_engines_print(
        r#"
fn main() {
    let a: u64 = 2
    let b: u64 = 3
    let c: u64 = 4
    let x: u64 = (a + b) * c
    let y: u64 = (a + 7) * 9
    let small: u32 = 5
    let wide: u64 = (small as u64 + 1) * c
    println("${x} ${y} ${wide}")
}
"#,
        "20 81 24\n",
    );
}

/// Guard: a shift still has its left operand's type next to comparisons that now have ids of their own, so the expected
/// type reaches a literal left operand and a narrower amount never conflicts. The shift tests of the previous change
/// (`int_inference_shift_amount_width_test.rs`) run unchanged.
/// Mutant: delete the `Shl | Shr` arm of `int_class_expr` (the shift gets a class of its own, so `17` loses the `let`'s
/// u64 and falls back to the default width).
#[test]
fn shifts_keep_their_left_operand_class() {
    assert_literal_width(
        r#"
fn f(trail: u32, x: u64, y: u64) -> u64 {
    let one: u64 = 17 << trail
    if (x >> trail) < (y >> trail) {
        return one
    }
    x >> trail
}
"#,
        "17",
        "u64",
    );
    assert_both_engines_print(
        r#"
fn main() {
    let a: u32 = 1
    let b: u32 = 2
    let x: u64 = 40
    let s: u32 = 3
    let one: u64 = 17 << s
    let lower = (a < b) == ((x >> s) < one)
    println("${one} ${lower}")
}
"#,
        "136 true\n",
    );
}

/// Folded constants keep the integer width of the expression they replace. Codegen folds `2 * 3` and `-7` into a
/// fresh literal; the inference gave the width to the source expression's class (the right operand, the unary's
/// operand), so the folded literal reads it there. Printed bare, `31536000000` is out of range for `i32`, and
/// `(6).pow(2)` and `(-7).abs()` are ambiguous numeric types, so the compiled engine fails.
/// Mutant: in `folded_int_literal_with_source_width`, pass `folded` instead of `original` to
/// `literal_text_and_width_from` (the lookup misses and the literal prints bare).
#[test]
fn folded_constants_keep_their_width() {
    assert_both_engines_print(
        r#"
fn main() {
    let ms = 1000 * 60 * 60 * 24 * 365
    let p = (2 * 3).pow(2)
    let r = (-7).abs()
    println("${ms} ${p} ${r}")
}
"#,
        "31536000000 36 7\n",
    );
}

/// A literal is located at its own token; an identifier at the token after it. When a statement ends with `n` and
/// the next starts with `7`, both sit at the `7`: the key's own-token bit keeps them apart, so the u64 tail never
/// meets the u32 parameter.
/// Mutant: make `located_at_own_token` return `false` (the `7` and `n` share an id again: a false numeric type
/// conflict, "must be U32 (identifier n type) but was U64").
#[test]
fn literal_after_an_identifier_has_its_own_id() {
    assert_both_engines_print(
        r#"
fn f(n: u32) -> u64 {
    let y = n
    7
}

fn main() {
    println("${f(1)}")
}
"#,
        "7\n",
    );
}
