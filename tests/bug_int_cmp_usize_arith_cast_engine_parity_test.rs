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

//! An `int` operand next to arithmetic on a `usize` (`x <= 3 * v.len()`, `x >= v.len() / 2`) casts the whole
//! arithmetic operand to `i64`: `((3_usize * v.len()) as i64)`. `as` binds tighter than every binary operator, so
//! a cast written after the unparenthesized operand (`3_usize * v.len() as i64`) casts only `v.len()`, and rustc
//! refuses the result (E0308 / E0277). The operand here is a map index, whose width the solver does not settle,
//! so the codegen cast path decides. Each case is built with rustc, run, and compared with `wj run --interpret`.
//!
//! Mutants (each must turn a named test red):
//! - `cast_source_needs_parens` returns `false` for every operand: all of `cmp_mul_and_div_of_len`,
//!   `cmp_add_sub_mod_of_len`, `cmp_len_times_len`, `cast_on_the_left_side`, `arith_with_len_product` fail.
//! - Only `*` / `/` children wrapped (`matches!(child, Mul | Div)`): `cmp_add_sub_mod_of_len` fails.
//! - The left-side cast passes `&left_str` instead of the wrapped source: `cast_on_the_left_side` fails.
//! - The wrap is limited to comparisons (`is_comparison && ...`): `arith_with_len_product` fails.
//! - `cast_source_needs_parens` returns `true` for every binary operand (double parentheses):
//!   `already_parenthesized_operand_is_not_wrapped_twice` fails.
//! - Either `narrow_unsigned` cast (`{} as usize`, left or right) passes the unwrapped string:
//!   `narrow_unsigned_side_cast_to_usize` fails.
//! - Either `expression_narrow_signed_width_for_len_compare` cast (`({} as i32)`, left or right) passes the
//!   unwrapped string: `narrow_signed_width_cast_of_len_arith` fails.
//! - Either `expression_unsigned_width_for_len_cast` cast (`({} as u16)`, left or right) passes the unwrapped
//!   string: `narrow_unsigned_width_cast_of_len_arith` fails.

use std::fs;
use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

const WJ: &str = env!("CARGO_BIN_EXE_wj");

fn interpreted(dir: &Path) -> String {
    let o = Command::new(WJ)
        .args(["run", "--interpret", "--no-lint"])
        .arg(dir.join("main.wj"))
        .output()
        .expect("wj run --interpret");
    assert!(
        o.status.success(),
        "interpreter failed:\n{}",
        String::from_utf8_lossy(&o.stderr)
    );
    String::from_utf8_lossy(&o.stdout).to_string()
}

/// Build `dir` to Rust and return the generated `main.rs` text and the output dir guard.
fn generated(dir: &Path) -> (String, TempDir) {
    let tmp = TempDir::new().unwrap();
    let out = tmp.path().join("out");
    let b = Command::new(WJ)
        .arg("build")
        .arg(dir)
        .arg("-o")
        .arg(&out)
        .args(["--no-cargo", "--no-lint"])
        .output()
        .expect("wj build");
    assert!(
        b.status.success(),
        "wj build failed:\n{}",
        String::from_utf8_lossy(&b.stderr)
    );
    let main_rs = fs::read_to_string(out.join("main.rs")).expect("main.rs");
    (main_rs, tmp)
}

/// Build `dir` to Rust, compile `main.rs` with rustc, run it, and return its stdout.
fn compiled(dir: &Path) -> String {
    let (main_rs, tmp) = generated(dir);
    let bin = tmp.path().join("prog");
    let c = Command::new("rustc")
        .arg(tmp.path().join("out").join("main.rs"))
        .arg("-o")
        .arg(&bin)
        .args(["--edition", "2021", "-A", "warnings"])
        .output()
        .expect("rustc");
    assert!(
        c.status.success(),
        "generated Rust does not compile:\n{}\n--- main.rs ---\n{main_rs}",
        String::from_utf8_lossy(&c.stderr)
    );
    let r = Command::new(&bin).output().unwrap();
    assert!(r.status.success());
    String::from_utf8_lossy(&r.stdout).to_string()
}

fn both_engines(src: &str, want: &str) {
    let tmp = TempDir::new().unwrap();
    fs::write(tmp.path().join("main.wj"), src).unwrap();
    assert_eq!(interpreted(tmp.path()), want, "interpreter output");
    assert_eq!(compiled(tmp.path()), want, "compiled output");
}

/// A map of `int` values: indexing it gives an `int` whose width the solver leaves to codegen.
const PRELUDE: &str = r#"
use std::collections::HashMap

fn counts() -> HashMap<string, int> {
    let mut m: HashMap<string, int> = HashMap::new()
    m.insert("a", 4)
    m.insert("b", 1)
    m
}
"#;

fn program(body: &str) -> String {
    format!("{PRELUDE}\nfn main() {{\n    let body = [1, 2, 3]\n    let m = counts()\n{body}\n}}\n")
}

#[test]
fn cmp_mul_and_div_of_len() {
    both_engines(
        &program(
            r#"    println("${m["a"] <= 3 * body.len()} ${m["a"] >= body.len() / 2} ${m["a"] > 3 * body.len()}")"#,
        ),
        "true true false\n",
    );
}

#[test]
fn cmp_add_sub_mod_of_len() {
    both_engines(
        &program(
            r#"    println("${m["a"] == body.len() + 1} ${m["b"] != body.len() - 2} ${m["b"] < body.len() % 2}")"#,
        ),
        "true false false\n",
    );
}

#[test]
fn cmp_len_times_len() {
    both_engines(
        &program(
            r#"    println("${m["a"] <= body.len() * body.len()} ${m["a"] == body.len() * body.len()}")"#,
        ),
        "true false\n",
    );
}

#[test]
fn cast_on_the_left_side() {
    both_engines(
        &program(
            r#"    println("${3 * body.len() >= m["a"]} ${body.len() / 2 < m["b"]} ${body.len() + 1 == m["a"]}")"#,
        ),
        "true false true\n",
    );
}

#[test]
fn arith_with_len_product() {
    both_engines(
        &program(
            r#"    println("${m["a"] + 3 * body.len()} ${m["a"] - body.len() / 2} ${m["a"] * (body.len() + 1)}")"#,
        ),
        "13 3 16\n",
    );
}

/// An operand that needed its own parentheses as an operand (`(v.len() + 1)` under `*`) keeps one pair.
#[test]
fn already_parenthesized_operand_is_not_wrapped_twice() {
    let src = program(r#"    println("${m["a"] * (body.len() + 1)}")"#);
    let tmp = TempDir::new().unwrap();
    fs::write(tmp.path().join("main.wj"), &src).unwrap();
    let (main_rs, _out) = generated(tmp.path());
    assert!(
        main_rs.contains("((body.len() + 1_usize) as i64)")
            && !main_rs.contains("(((body.len() + 1_usize)) as i64)"),
        "the parenthesized operand should be cast with one pair of parentheses:\n{main_rs}"
    );
}

/// Like `program`, with a map of the given narrow width instead of `int`.
fn program_of(width: &str, body: &str) -> String {
    format!(
        "use std::collections::HashMap\n\nfn counts() -> HashMap<string, {width}> {{\n    let mut m: HashMap<string, {width}> = HashMap::new()\n    m.insert(\"a\", 4)\n    m.insert(\"b\", 1)\n    m\n}}\n\nfn main() {{\n    let body = [1, 2, 3]\n    let m = counts()\n{body}\n}}\n"
    )
}

/// Covers `narrow_unsigned`, `{} as usize` on the narrow unsigned side, left (`m["a"] * m["b"] <= ...`) and
/// right (`... >= m["a"] * m["b"]`): `(m["a"] * m["b"]) as usize`.
#[test]
fn narrow_unsigned_side_cast_to_usize() {
    both_engines(
        &program_of(
            "u32",
            r#"    println("${m["a"] * m["b"] <= body.len()} ${body.len() >= m["a"] * m["b"]}")"#,
        ),
        "false false\n",
    );
}

/// Covers `expression_narrow_signed_width_for_len_compare`, `({} as i32)` on the usize side, right
/// (`m["a"] <= 3 * body.len()`) and left (`3 * body.len() < m["a"]`): `((3_usize * body.len()) as i32)`.
#[test]
fn narrow_signed_width_cast_of_len_arith() {
    both_engines(
        &program_of(
            "i32",
            r#"    println("${m["a"] <= 3 * body.len()} ${3 * body.len() < m["a"]}")"#,
        ),
        "true false\n",
    );
}

/// Covers `expression_unsigned_width_for_len_cast`, `({} as u16)` on the usize side, right and left:
/// `((3_usize * body.len()) as u16)`.
#[test]
fn narrow_unsigned_width_cast_of_len_arith() {
    both_engines(
        &program_of(
            "u16",
            r#"    println("${m["a"] <= 3 * body.len()} ${3 * body.len() < m["a"]}")"#,
        ),
        "true false\n",
    );
}
