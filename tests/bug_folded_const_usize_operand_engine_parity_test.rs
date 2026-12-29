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

//! A literal-only operand (`200 * 2`) has no width of its own, like the single literal constant folding prints for
//! it (`400`): beside a `usize` it is a `usize`, beside an `int` it is an `int`. `visited < 200 * 2 * tr.height()`,
//! with every operand `usize`, compiled to `((visited as i64)) < (400_usize * (tr.height() as i64))` and rustc
//! refused it (E0308, E0277): the cast deciders asked for a bare literal node and took the literal-only expression
//! for a typed `int`. Each case is built with rustc, run, and compared with `wj run --interpret`; the all-`usize`
//! cases also check that the generated Rust has no `as i64` at all.
//!
//! Mutants (each must turn a named test red):
//! - `comparison_other_side_needs_len_as_i64` asks for a bare `Literal::Int` again instead of
//!   `expression_is_literal_only_int`: `fold_on_the_right_of_a_comparison`, `fold_on_the_left_of_a_comparison` and
//!   `fold_inside_a_call_argument` fail (the `usize` side is cast to `i64`).
//! - `right_is_int_literal` in `generate_binary_expression` asks for a bare `Literal::Int` again:
//!   `fold_beside_an_int_still_casts_the_usize_side` fails (`budget + 400_usize`).
//! - `left_is_int_literal` and the `comparison_other_side_needs_len_as_i64` check both ask for a bare
//!   `Literal::Int` again: `fold_inside_a_call_argument` fails on `take(200 * 2 * tr.height())` as well.
//! - The literal-only peer branches of `generate_binary_expression` set the literal's slot to `usize` whatever the
//!   peer is: `fold_beside_a_u32_field` fails (`400_usize * u.height()`).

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

/// Build `dir` to Rust, compile `main.rs` with rustc, run it, and return the generated text and its stdout.
fn compiled(dir: &Path) -> (String, String) {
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
    (main_rs, String::from_utf8_lossy(&r.stdout).to_string())
}

/// Run `src` in both engines, require the same output `want`, and return the generated Rust.
fn both_engines(src: &str, want: &str) -> String {
    let tmp = TempDir::new().unwrap();
    fs::write(tmp.path().join("main.wj"), src).unwrap();
    assert_eq!(interpreted(tmp.path()), want, "interpreter output");
    let (main_rs, out) = compiled(tmp.path());
    assert_eq!(out, want, "compiled output");
    main_rs
}

/// Every operand is `usize`: the generated Rust needs no conversion at all.
fn assert_no_i64_cast(main_rs: &str) {
    assert!(
        !main_rs.contains(" as i64"),
        "an all-usize expression should compile without casts:\n{main_rs}"
    );
}

/// A struct whose method returns a declared `usize`, a `usize` formal, and `usize` / `int` locals.
const PRELUDE: &str = r#"
struct T { h: usize }
impl T { fn height(self) -> usize { self.h } }
fn take(n: usize) -> usize { n + 1 }
fn show(b: bool) -> string { if b { "yes" } else { "no" } }
"#;

fn program(body: &str) -> String {
    format!(
        "{PRELUDE}\nfn main() {{\n    let tr = T {{ h: 3 }}\n    let visited: usize = 5\n    let budget: int = -5\n{body}\n}}\n"
    )
}

#[test]
fn fold_on_the_right_of_a_comparison() {
    let main_rs = both_engines(
        &program(
            r#"    assert(visited < 200 * 2 * tr.height(), "x")
    println("${visited < 200 * 2 * tr.height()} ${visited >= tr.height() * (2 * 3)}")"#,
        ),
        "true false\n",
    );
    assert_no_i64_cast(&main_rs);
}

#[test]
fn fold_on_the_left_of_a_comparison() {
    let main_rs = both_engines(
        &program(
            r#"    println("${200 * 2 * tr.height() > visited} ${2 * 3 * tr.height() <= visited} ${(2 * 3) * tr.height() == visited}")"#,
        ),
        "true false false\n",
    );
    assert_no_i64_cast(&main_rs);
}

#[test]
fn fold_inside_a_call_argument() {
    let main_rs = both_engines(
        &program(
            r#"    println("${take(200 * 2 * tr.height())} ${show(visited < 2 * 3 * tr.height())} ${visited < take(2 * 3 * tr.height())}")"#,
        ),
        "1201 yes true\n",
    );
    assert_no_i64_cast(&main_rs);
}

/// A `u32` peer keeps the literal at `u32`: the literal-only operand takes its peer's width, not `usize`.
#[test]
fn fold_beside_a_u32_field() {
    both_engines(
        r#"
struct U { h: u32 }
impl U { fn height(self) -> u32 { self.h } }
fn main() {
    let u = U { h: 3 }
    let seen: u32 = 5
    println("${seen < 200 * 2 * u.height()} ${200 * 2 * u.h >= seen} ${seen == u.height() * (2 * 3)}")
}
"#,
        "true true false\n",
    );
}

/// Beside an `int` the literal-only operand is an `int`, and the comparison with a `usize` still casts the `usize`
/// side to `i64`.
#[test]
fn fold_beside_an_int_still_casts_the_usize_side() {
    let main_rs = both_engines(
        &program(
            r#"    println("${tr.height() > 200 * 2 * budget} ${budget + 200 * 2 < tr.height()} ${2 * 3 + budget < tr.height()}")"#,
        ),
        "true false true\n",
    );
    assert!(
        main_rs.contains("(tr.height() as i64)"),
        "the usize side of an int comparison should be cast to i64:\n{main_rs}"
    );
}
