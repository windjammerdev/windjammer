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
