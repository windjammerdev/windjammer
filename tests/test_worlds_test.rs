//! Simulated test simulations (`std::test::TestEnv`, `simulate`): a test builds the world its code runs in (files, a clock, a
//! seed, standard input) and reads back what the code left there (standard output and error, files). The interpreter
//! runs them; a compiled build stops with `WJ0209` before generating code.

use std::fs;
use std::path::Path;
use std::process::Command;

const WJ: &str = env!("CARGO_BIN_EXE_wj");

struct Out {
    code: i32,
    stdout: String,
    stderr: String,
}

/// Run `wj args <file>` in a fresh directory holding a copy of `tests/test_worlds/<file>`.
fn wj_on(file: &str, args: &[&str]) -> (Out, tempfile::TempDir) {
    wj_in(file, args, file)
}

/// Run `wj args <target>` in a fresh directory holding a copy of `tests/test_worlds/<file>`.
fn wj_in(file: &str, args: &[&str], target: &str) -> (Out, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let src = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/test_worlds")
        .join(file);
    fs::copy(src, dir.path().join(file)).unwrap();
    let o = Command::new(WJ)
        .current_dir(dir.path())
        .env_remove("WJ_CAPS")
        .args(args)
        .arg(target)
        .output()
        .unwrap();
    let out = Out {
        code: o.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&o.stdout).into(),
        stderr: String::from_utf8_lossy(&o.stderr).into(),
    };
    (out, dir)
}

#[test]
fn worlds_run_in_the_interpreter() {
    let (out, _dir) = wj_on("worlds_test.wj", &["test", "--interpret"]);
    assert_eq!(
        out.code, 0,
        "stdout:\n{}\nstderr:\n{}",
        out.stdout, out.stderr
    );
    assert!(out.stdout.contains("6 passed; 0 failed"), "{}", out.stdout);
}

/// The directory form (`wj test --interpret .`, as the book's samples run) gives a world the same files and clock.
#[test]
fn worlds_run_when_the_tests_are_found_in_a_directory() {
    let (out, dir) = wj_in("worlds_test.wj", &["test", "--interpret"], ".");
    assert_eq!(
        out.code, 0,
        "stdout:\n{}\nstderr:\n{}",
        out.stdout, out.stderr
    );
    assert!(out.stdout.contains("6 passed; 0 failed"), "{}", out.stdout);
    let left: Vec<_> = fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(left, ["worlds_test.wj"], "a world's file reached the disk");
}

/// A body that panics leaves the world's writes and prints in the world, and the misuses of a world are errors that
/// name the call.
#[test]
fn a_failing_world_keeps_its_effects_and_misuse_names_the_call() {
    let (out, dir) = wj_on("failing_test.wj", &["test", "--interpret"]);
    let all = format!("{}{}", out.stdout, out.stderr);
    assert_ne!(out.code, 0, "{all}");
    assert!(all.contains("0 passed; 3 failed"), "{all}");
    assert!(all.contains("boom inside the world"), "{all}");
    assert!(
        !all.contains("captured by the world"),
        "the world's stdout reached the real one:\n{all}"
    );
    assert!(
        !dir.path().join("never.txt").exists(),
        "a file written in the world reached the disk"
    );
    assert!(
        all.contains("TestEnv::with_seed: the environment has already run"),
        "{all}"
    );
    assert!(
        all.contains("simulate: this environment is already running"),
        "{all}"
    );
}

/// A compiled test that uses a world stops at compile time, naming the item and the way to run it.
#[test]
fn a_compiled_test_with_a_world_stops_before_generating_code() {
    let (out, dir) = wj_on("worlds_test.wj", &["test"]);
    assert_ne!(
        out.code, 0,
        "stdout:\n{}\nstderr:\n{}",
        out.stdout, out.stderr
    );
    assert!(
        out.stderr
            .contains("error[WJ0209]: `std::test::simulate` runs only in the interpreter"),
        "{}",
        out.stderr
    );
    assert!(
        out.stderr
            .contains("error[WJ0209]: `std::test::TestEnv` runs only in the interpreter"),
        "{}",
        out.stderr
    );
    assert!(
        out.stderr
            .contains("help: run the tests with `wj test --interpret`"),
        "{}",
        out.stderr
    );
    assert!(
        out.stderr
            .contains("the build stops before generating code"),
        "{}",
        out.stderr
    );
    assert!(
        !dir.path().join("Cargo.toml").exists() && !dir.path().join("build").exists(),
        "code was generated"
    );
}

#[test]
fn a_compiled_build_with_a_world_stops_before_generating_code() {
    let (out, _dir) = wj_on("worlds_test.wj", &["build"]);
    assert_ne!(
        out.code, 0,
        "stdout:\n{}\nstderr:\n{}",
        out.stdout, out.stderr
    );
    assert!(
        out.stderr
            .contains("error[WJ0209]: `std::test::simulate` runs only in the interpreter"),
        "{}",
        out.stderr
    );
}

/// A task runs in the environment it was started in, whoever runs while it waits, and an environment outside the one
/// running is still its own: its files, output and clock are not the inner one's.
#[test]
fn tasks_and_nested_worlds_keep_to_their_own_world() {
    let (out, dir) = wj_on("tasks_test.wj", &["test", "--interpret"]);
    assert_eq!(
        out.code, 0,
        "stdout:\n{}\nstderr:\n{}",
        out.stdout, out.stderr
    );
    assert!(out.stdout.contains("3 passed; 0 failed"), "{}", out.stdout);
    assert!(
        !dir.path().join("escaped.txt").exists(),
        "a task started in a world wrote to the real file system"
    );
}
