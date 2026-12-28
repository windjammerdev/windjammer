#![cfg(any(
    not(any(
        feature = "parser_tests",
        feature = "analyzer_tests",
        feature = "codegen_tests",
        feature = "interpreter_tests",
        feature = "conformance_tests",
        feature = "integration_tests",
    )),
    feature = "interpreter_tests",
))]

//! `wj test --interpret` runs the same checker as `wj run --interpret` and `wj check`: a test file the checker refuses
//! never runs, the run exits non-zero, and the checker's own diagnostic (code and message) is printed. A test file the
//! checker accepts still runs and passes. Historical miss: the interpreted test path ran only the build gates, so a
//! test file with `let x: int = "s"` ran and passed.

use std::process::{Command, Output};
use tempfile::TempDir;

const WJ: &str = env!("CARGO_BIN_EXE_wj");

fn run_tests(src: &str) -> (TempDir, Output) {
    let dir = TempDir::new().unwrap();
    std::fs::write(dir.path().join("prog_test.wj"), src).unwrap();
    let out = Command::new(WJ)
        .args(["test", "--interpret"])
        .current_dir(dir.path())
        .env("NO_COLOR", "1")
        .env_remove("WJ_AGENT")
        .output()
        .unwrap();
    (dir, out)
}

fn text(o: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
}

/// Red before the fix: the type mismatch was never checked, so the test ran, passed, and the exit status was 0.
#[test]
fn interpreted_test_with_a_type_mismatch_is_refused_with_the_checkers_diagnostic() {
    let (dir, out) = run_tests("@test\nfn test_mismatch() {\n    let x: int = \"s\"\n    assert_eq(1, 1)\n}\n");
    let all = text(&out);
    assert!(!out.status.success(), "a test file the checker refuses must fail the run:\n{all}");
    assert!(all.contains("error[WJ0003]") && all.contains("mismatched types"), "the checker's diagnostic is printed:\n{all}");
    assert!(!all.contains("test result: ok") && !all.contains("1 passed"), "no test ran:\n{all}");
    // the same diagnostic `wj check` gives
    let check = Command::new(WJ).arg("check").arg(dir.path().join("prog_test.wj")).env("NO_COLOR", "1").output().unwrap();
    assert!(!check.status.success() && text(&check).contains("error[WJ0003]"), "control: wj check refuses it too:\n{}", text(&check));
}

/// Control: a valid test file still runs and passes.
#[test]
fn interpreted_test_the_checker_accepts_still_passes() {
    let (_dir, out) = run_tests("@test\nfn test_ok() {\n    let x: int = 2\n    assert_eq(x + 1, 3)\n}\n");
    let all = text(&out);
    assert!(out.status.success(), "a valid test file passes:\n{all}");
    assert!(!all.contains("error["), "no checker error:\n{all}");
}
