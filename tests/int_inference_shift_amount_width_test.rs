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

//! A shift amount keeps its own integer width. In `<<` and `>>` the right operand may be any integer type and the
//! result has the left operand's type, as in Rust. The integer inference pushes an expected type (a parameter, a `let`
//! annotation, a compound target) only into the left operand, and never unifies the amount with the left operand or
//! with the result.
//!
//! Before the fix a shift's expression id aliased its amount's (a Binary is located at the token after its right
//! operand, which is also where the amount is), so `w.put(x >> trail, sig)` with `put(v: u64, ..)` and `trail: u32`
//! failed `wj check` with "Type conflict: must be U32 (identifier trail type) but was U64".
//!
//! Each program runs in both engines; the interpreter refuses a program `wj check` rejects, so both go red together.

use std::process::Command;
use tempfile::TempDir;
use windjammer::{lexer, parser, type_inference};

const WJ: &str = env!("CARGO_BIN_EXE_wj");

/// `tz` returns a u32 shift amount; `take` wants a u64 value and a u32 count.
const HELPERS: &str = r#"
fn tz(x: u64) -> u32 {
    let mut n: u32 = 0
    let mut v = x
    while v > 0 && v % 2 == 0 {
        v = v / 2
        n = n + 1
    }
    n
}

fn take(v: u64, bits: u32) -> u64 {
    v + (bits as u64)
}
"#;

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

fn assert_both_engines_print(main: &str, expected: &str) {
    let source = format!("{HELPERS}\n{main}");
    for engine in ["--interpret", "--compiled"] {
        assert_eq!(run(&source, engine), expected, "{engine}\n{source}");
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
    let found: Vec<&str> = inference
        .inferred_types
        .iter()
        .filter(|(id, _)| (id.line, id.col) == (line, col))
        .map(|(_, ty)| ty.rust_suffix())
        .collect();
    assert_eq!(found, [width], "`{number}` at {line}:{col} of:\n{source}");
}

/// A u64 method parameter receives `x >> trail` with a u32 amount.
/// Mutant: delete the `Shl | Shr` redirect in `get_expr_id` (the shift aliases its amount's id again).
#[test]
fn method_call_argument_keeps_the_amount_width() {
    assert_both_engines_print(
        r#"
pub struct W { pub acc: u64 }

impl W {
    pub fn put(self, v: u64, bits: u32) {
        self.acc = self.acc + v + (bits as u64)
    }
}

fn main() {
    let mut w = W { acc: 0 }
    let x: u64 = 40
    let mut pt: u32 = 1
    let sig: u32 = 3
    let trail = tz(x)
    w.put(x >> trail, sig)
    if trail >= pt {
        pt = trail
    }
    println("${w.acc} ${pt}")
}
"#,
        "8 3\n",
    );
}

/// A u32 fn parameter receives `x >> s` with a u64 amount, and `(x << k) >> k` with an `int` amount.
/// Mutant: delete the `Shl | Shr` redirect in `get_expr_id`.
#[test]
fn fn_call_argument_keeps_the_amount_width() {
    assert_both_engines_print(
        r#"
fn narrow(v: u32) -> u32 {
    v + 1
}

fn main() {
    let x: u32 = 40
    let s: u64 = 3
    let k: int = 2
    let y = narrow(x >> s)
    let q = narrow((x << k) >> k)
    println("${y} ${q}")
}
"#,
        "6 41\n",
    );
}

/// An annotated `let` of a narrower type than the amount.
/// Mutant: delete the `Shl | Shr` redirect in `get_expr_id`.
#[test]
fn annotated_let_keeps_the_amount_width() {
    assert_both_engines_print(
        r#"
fn main() {
    let x: u32 = 40
    let s: u64 = 3
    let z: u32 = x >> s
    let w: u64 = 64
    let k: int = 2
    let r: u64 = w >> k
    println("${z} ${r}")
}
"#,
        "5 16\n",
    );
}

/// `>>=` and `<<=` with a u32 amount on a u64 target.
/// Mutant: delete the `CompoundOp::Shl | CompoundOp::Shr` early return in the assignment arm of
/// `collect_statement_constraints` (the amount is unified with the target again).
#[test]
fn compound_shift_assignment_keeps_the_amount_width() {
    assert_both_engines_print(
        r#"
fn main() {
    let x: u64 = 40
    let trail = tz(x)
    let mut y: u64 = x
    y >>= trail
    let shifted = y
    y <<= trail
    println("${shifted} ${y}")
}
"#,
        "5 40\n",
    );
}

/// `<<`: a u64 left operand and a literal left operand, both with a u32 amount.
/// Mutants: delete the `Shl | Shr` redirect in `get_expr_id`; or, in the shift arm of
/// `collect_binary_op_constraints`, call the two-way `propagate_typed_operand_to_literal` (the u32 amount then types
/// the literal `17`, and `let one: u64 = 17 << trail` fails).
#[test]
fn shift_left_keeps_the_amount_width() {
    assert_both_engines_print(
        r#"
fn main() {
    let x: u64 = 5
    let trail = tz(8)
    let y = take(x << trail, 0)
    let one: u64 = 17 << trail
    println("${y} ${one}")
}
"#,
        "40 136\n",
    );
}

/// The literal left operand of a shift takes the expected type, not the amount's.
/// Mutants: as for `shift_left_keeps_the_amount_width` (with the two-way propagation `17` is `u32`).
#[test]
fn literal_left_operand_takes_the_expected_type() {
    assert_literal_width(
        r#"
fn f(trail: u32) -> u64 {
    let one: u64 = 17 << trail
    one
}
"#,
        "17",
        "u64",
    );
}

/// Guard: `u64 >> u64` and `u64 >>= u64` still work, and a literal shifted into a u64 keeps all 64 bits.
/// Green before and after the fix, and no deletion in this change turns it red: it pins equal-width shifts against
/// an over-correction elsewhere (for example a mutant that types the shift result from a narrower default).
#[test]
fn same_width_shift_still_works() {
    assert_both_engines_print(
        r#"
fn main() {
    let x: u64 = 1099511627776
    let s: u64 = 3
    let y = take(x >> s, 1)
    let mut z: u64 = x
    z >>= s
    let big: u64 = 1 << 40
    println("${y} ${z} ${big}")
}
"#,
        "137438953473 137438953472 1099511627776\n",
    );
}
