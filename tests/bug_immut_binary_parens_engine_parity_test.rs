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

//! Parity: grouping in `const`/`static` initializers survives codegen. The syntax tree has no
//! parenthesis node, so constant expressions must re-derive the grouping from operator
//! precedence, as statement expressions do. Without it `A * (B + C)` compiles as `A * B + C`.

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

const PROGRAM: &str = r#"
const A: f32 = 2.0
const B: f32 = 3.0
const C: f32 = 4.0
const K: f32 = A * (B + C)
const K2: f32 = 16777216.0 + (1.0 + 1.0)
static S: f32 = A * (B + C)

fn main() {
    println("${K}")
    println("${K2}")
    println("${S}")
}
"#;

#[test]
fn const_initializer_grouping_matches_interpreter() {
    let tmp = TempDir::new().unwrap();
    write_files(tmp.path(), &[("main.wj", PROGRAM)]);
    let want = interpreted(tmp.path());
    let lines: Vec<&str> = want.lines().map(str::trim).collect();
    assert_eq!(lines, ["14", "16777218", "14"]);
    assert_eq!(compiled(tmp.path()), want);
}

#[test]
fn const_initializer_emits_parentheses() {
    let tmp = TempDir::new().unwrap();
    write_files(tmp.path(), &[("main.wj", PROGRAM)]);
    let rs = emitted(tmp.path());
    assert!(rs.contains("A * (B + C)"), "grouping lost in const:\n{rs}");
    assert!(
        rs.contains("16777216.0 + (1.0 + 1.0)")
            || rs.contains("16777216_f32 + (1_f32 + 1_f32)")
            || rs.contains("+ (1"),
        "same-operator grouping lost:\n{rs}"
    );
}
