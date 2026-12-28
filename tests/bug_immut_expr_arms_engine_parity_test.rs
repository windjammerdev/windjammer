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
    feature = "interpreter_tests",
))]

//! Parity: casts, unary operands and receivers in `const`/`static` initializers survive codegen.
//! The const path used to emit `true` for any expression it did not handle (a cast became `true`),
//! and dropped the grouping under a unary minus or a method receiver.

use std::fs;
use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

const WJ: &str = env!("CARGO_BIN_EXE_wj");

fn write_files(dir: &Path, files: &[(&str, &str)]) {
    fs::create_dir_all(dir).unwrap();
    for (name, body) in files {
        fs::write(dir.join(name), body).unwrap();
    }
}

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

/// Build `dir` to Rust and return the generated `main.rs`.
fn emitted(dir: &Path) -> String {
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
    fs::read_to_string(out.join("main.rs")).expect("main.rs")
}

fn compiled(dir: &Path) -> String {
    let tmp = TempDir::new().unwrap();
    let main_rs = emitted(dir);
    let src = tmp.path().join("root.rs");
    fs::write(&src, main_rs).unwrap();
    let bin = tmp.path().join("prog");
    let c = Command::new("rustc")
        .arg(&src)
        .arg("-o")
        .arg(&bin)
        .args(["--edition", "2021", "-A", "warnings"])
        .output()
        .expect("rustc");
    assert!(
        c.status.success(),
        "generated Rust does not compile:\n{}",
        String::from_utf8_lossy(&c.stderr)
    );
    let r = Command::new(&bin).output().unwrap();
    assert!(r.status.success());
    String::from_utf8_lossy(&r.stdout).to_string()
}

const CAST: &str = r#"
const N: int = 3
const K: f32 = (N as f32) * 2.0
static S: f32 = (N as f32) * 2.0

fn main() {
    println("${K}")
    println("${S}")
}
"#;

const UNARY: &str = r#"
const A: f32 = 2.0
const B: f32 = 3.0
const U: f32 = -(A + B)
static S: f32 = -(A + B)

fn main() {
    println("${U}")
    println("${S}")
}
"#;

const RECEIVER: &str = r#"
const A: f32 = 2.0
const B: f32 = 3.0
const R: f32 = (A - B).abs()
static S: f32 = (A - B).abs()

fn main() {
    println("${R}")
    println("${S}")
}
"#;

fn check(program: &str, expected: [&str; 2]) {
    let tmp = TempDir::new().unwrap();
    write_files(tmp.path(), &[("main.wj", program)]);
    let want = interpreted(tmp.path());
    let lines: Vec<&str> = want.lines().map(str::trim).collect();
    assert_eq!(lines, expected);
    assert_eq!(compiled(tmp.path()), want);
    let rs = emitted(tmp.path());
    for line in rs
        .lines()
        .filter(|l| l.contains("const ") || l.contains("static "))
    {
        assert!(
            !line
                .split(|c: char| !c.is_alphanumeric() && c != '_')
                .any(|w| w == "true"),
            "placeholder `true` in a constant:\n{line}"
        );
    }
}

// Interpreted 3 as f32 * 2.0 = 6; the placeholder compiled `true * 2.0` (does not build).
#[test]
fn const_cast_matches_interpreter() {
    check(CAST, ["6", "6"]);
}

// Interpreted -(2 + 3) = -5; the lost grouping compiled `(-A + B)` = 1.
#[test]
fn const_unary_minus_over_binary_matches_interpreter() {
    check(UNARY, ["-5", "-5"]);
}

// Interpreted (2 - 3).abs() = 1; the lost grouping compiled `A - B.abs()` = -1.
#[test]
fn const_binary_receiver_matches_interpreter() {
    check(RECEIVER, ["1", "1"]);
}

const NEG_CAST: &str = r#"
const K: u8 = (-1) as u8
static S: u8 = (-1) as u8

fn main() {
    println("${K}")
    println("${S}")
}
"#;

// Interpreted (-1) as u8 = 255; a bare `-1 as u8` in Rust is E0600.
#[test]
fn const_negative_literal_cast_matches_interpreter() {
    check(NEG_CAST, ["255", "255"]);
}

const STRUCT_CONST: &str = r#"
struct Point {
    x: f32,
    y: f32,
}

const ORIGIN: Point = Point { x: 1.5, y: 2.5 }
static START: Point = Point { x: 3.0, y: 4.0 }

fn main() {
    println("${ORIGIN.x} ${ORIGIN.y}")
    println("${START.x} ${START.y}")
}
"#;

// Interpreted: "1.5 2.5" and "3 4". The const path used to emit the placeholder `true` for a struct literal.
#[test]
fn const_and_static_struct_literal_match_interpreter() {
    let tmp = TempDir::new().unwrap();
    write_files(tmp.path(), &[("main.wj", STRUCT_CONST)]);
    let want = interpreted(tmp.path());
    let lines: Vec<&str> = want.lines().map(str::trim).collect();
    assert_eq!(lines, ["1.5 2.5", "3 4"]);
    assert_eq!(compiled(tmp.path()), want);
}

const INVARIANT: &str = r#"
@invariant((1..v.len()).all(|k| v[k - 1] <= v[k]))
fn first(v: Vec<int>) -> int {
    v[0]
}

fn main() {
    println("${first([1, 2, 3])}")
}
"#;

// `@invariant` takes the full expression generator like `@requires`: a range and a closure survive.
#[test]
fn invariant_condition_keeps_closure() {
    let tmp = TempDir::new().unwrap();
    write_files(tmp.path(), &[("main.wj", INVARIANT)]);
    let rs = emitted(tmp.path());
    let line = rs
        .lines()
        .find(|l| l.contains("test::invariant("))
        .unwrap_or_else(|| panic!("no invariant check:\n{rs}"));
    assert!(
        line.contains(".all(|"),
        "closure lost in invariant:\n{line}"
    );
    assert!(
        !line.contains("invariant(true"),
        "placeholder in invariant:\n{line}"
    );
}
