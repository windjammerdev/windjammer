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

//! `const COLORS: Vec<string> = ["red", "blue"]` must print both elements in the interpreter and in
//! the compiled program (it used to compile to `const COLORS: Vec<String> = true;`).

use std::fs;
use std::process::Command;
use tempfile::TempDir;

const WJ: &str = env!("CARGO_BIN_EXE_wj");

const PROGRAM: &str = r#"
const COLORS: Vec<string> = ["red", "blue"]

fn main() {
    for color in COLORS {
        println(color)
    }
}
"#;

#[test]
fn const_vec_list_runs_interpreted_and_compiled() {
    let tmp = TempDir::new().expect("tempdir");
    let src = tmp.path().join("main.wj");
    fs::write(&src, PROGRAM).unwrap();

    let interp = Command::new(WJ)
        .args(["run", "--interpret", "--no-lint"])
        .arg(&src)
        .current_dir(tmp.path())
        .output()
        .expect("wj run --interpret");
    assert!(interp.status.success(), "interpreted run failed:\n{}", String::from_utf8_lossy(&interp.stderr));
    let interp_out = String::from_utf8_lossy(&interp.stdout).to_string();
    assert_eq!(interp_out.lines().collect::<Vec<_>>(), ["red", "blue"], "interpreted: {interp_out}");

    let out = tmp.path().join("build");
    let build = Command::new(WJ).args(["build", "--no-lint"]).arg(&src).arg("--output").arg(&out).output().expect("wj build");
    assert!(build.status.success(), "compiled build failed:\n{}", String::from_utf8_lossy(&build.stderr));
    let run = Command::new("cargo").current_dir(&out).args(["run", "--quiet"]).output().expect("cargo run");
    assert!(run.status.success(), "compiled run failed:\n{}", String::from_utf8_lossy(&run.stderr));
    assert_eq!(String::from_utf8_lossy(&run.stdout), interp_out, "compiled and interpreted output differ");
}
