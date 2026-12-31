#![cfg(any(
    not(any(
        feature = "parser_tests",
        feature = "analyzer_tests",
        feature = "codegen_tests",
        feature = "interpreter_tests",
        feature = "conformance_tests",
        feature = "integration_tests",
    )),
    feature = "integration_tests",
))]

//! A cast applies to its whole operand. In a float argument position,
//! `v.push(((k + 5) % 1000) as f64)` emitted `((k + 5_i64) as f64) % 1000_i64`:
//! the argument's `f64` target reached the integer sum inside the cast, and rustc
//! rejected `f64 % i64` (E0277). The compiled program and the interpreter must
//! print the same integer results.

#[path = "common/test_utils.rs"]
mod test_utils;

use std::fs;
use std::path::PathBuf;

const SRC: &str = r#"
fn scale(x: f64) -> f64 {
    x
}

fn main() {
    let k = 7
    let mut v: Vec<f64> = Vec::new()
    v.push(((k + 5) % 1000) as f64)
    v.push(((k + 5) / 2) as f64)
    v.push(((k + 5) * 3) as f64)
    v.push((((k + 5) % 1000) as i32) as f64)
    let mut w: Vec<f32> = Vec::new()
    w.push(((k + 5) % 1000) as f32)
    println("${v[0]}")
    println("${v[1]}")
    println("${v[2]}")
    println("${v[3]}")
    println("${w[0]}")
    println("${scale(((k + 5) % 1000) as f64)}")
}
"#;

const EXPECTED: [&str; 6] = ["12", "6", "36", "12", "12", "12"];

fn wj() -> std::process::Command {
    std::process::Command::new(PathBuf::from(env!("CARGO_BIN_EXE_wj")))
}

#[test]
fn cast_of_parenthesized_int_arithmetic_in_float_argument_runs_compiled() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().to_path_buf();
    fs::write(dir.join("cast_paren.wj"), SRC).unwrap();

    let out = wj()
        .args(["build", "--no-cargo", "cast_paren.wj"])
        .current_dir(&dir)
        .output()
        .expect("run wj build");
    assert!(
        out.status.success(),
        "wj build failed:\n{}\n{}",
        String::from_utf8_lossy(&out.stderr),
        String::from_utf8_lossy(&out.stdout)
    );
    let rs = fs::read_to_string(dir.join("build/cast_paren.rs")).unwrap();
    assert!(
        !rs.contains("(k + 5_i64) as f64)") && !rs.contains("(k + 5_i64) as f32)"),
        "the cast's float target must not reach `k + 5` inside the cast:\n{rs}"
    );

    let target = test_utils::cargo_build_generated(&dir.join("build"));
    let run = std::process::Command::new(target.join("debug/cast_paren"))
        .current_dir(&dir)
        .output()
        .expect("run program");
    assert!(
        run.status.success(),
        "program failed:\n{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert_eq!(stdout.lines().collect::<Vec<_>>(), EXPECTED);
}

#[test]
fn cast_of_parenthesized_int_arithmetic_in_float_argument_interprets_the_same() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().to_path_buf();
    fs::write(dir.join("cast_paren.wj"), SRC).unwrap();

    let run = wj()
        .args(["run", "--interpret", "--no-lint", "cast_paren.wj"])
        .current_dir(&dir)
        .output()
        .expect("run wj run --interpret");
    assert!(
        run.status.success(),
        "interpreter failed:\n{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert_eq!(stdout.lines().collect::<Vec<_>>(), EXPECTED);
}
