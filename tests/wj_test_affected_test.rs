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

//! `wj test --affected [--base REV]`: only the tests that reach a definition changed since REV (default `HEAD`) are
//! listed and run. When the change set cannot be mapped to definitions (no git work tree, a shallow clone, an unknown
//! revision, a changed file outside the tested programs, a change outside any definition, a removed definition, a
//! changed constant), every test runs and the run says why. Doctests have no reach: every doctest runs whenever
//! anything changed, and on every fallback.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

const WJ: &str = env!("CARGO_BIN_EXE_wj");

fn wj(dir: &Path, args: &[&str]) -> (String, String, i32) {
    let o = Command::new(WJ)
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    (
        String::from_utf8_lossy(&o.stdout).to_string(),
        String::from_utf8_lossy(&o.stderr).to_string(),
        o.status.code().unwrap_or(-1),
    )
}

fn git(dir: &Path, args: &[&str]) {
    let o = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.email=t@t",
            "-c",
            "user.name=t",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(
        o.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&o.stderr)
    );
}

const LIB: &str = r#"
pub struct Square {
    pub side: int,
}

pub const LIMIT: int = 5

pub fn area(s: Square) -> int {
    s.side * s.side
}

pub fn perimeter(s: Square) -> int {
    4 * s.side
}

pub fn unused() -> int {
    0
}

/// Doubles a number. Only this example calls it.
///
/// ```wj
/// assert_eq(double(2), 4)
/// ```
pub fn double(n: int) -> int {
    n * 2
}
"#;

/// Write the package's files into `d`: a library without tests, and tests in two files under `tests/`.
fn write_package(d: &Path) {
    fs::create_dir_all(d.join("src")).unwrap();
    fs::create_dir_all(d.join("tests")).unwrap();
    fs::write(
        d.join("wj.toml"),
        "[package]\nname = \"shapes\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    // only the package's sources are tracked; whatever a run writes beside them is ignored
    fs::write(
        d.join(".gitignore"),
        "/*\n!/src/\n!/tests/\n!/wj.toml\n!/.gitignore\n",
    )
    .unwrap();
    fs::write(d.join("src/lib.wj"), LIB).unwrap();
    fs::write(
        d.join("tests/area_test.wj"),
        r#"
use shapes::{Square, area}

@test
fn test_area() {
    assert_eq(area(Square { side: 3 }), 9)
}
"#,
    )
    .unwrap();
    fs::write(
        d.join("tests/perimeter_test.wj"),
        r#"
use shapes::{Square, perimeter}

@test
fn test_perimeter() {
    assert_eq(perimeter(Square { side: 2 }), 8)
}

@test
fn test_arithmetic() {
    assert_eq(1 + 1, 2)
}
"#,
    )
    .unwrap();
}

/// The package, committed as the only commit of a fresh repository.
fn repo() -> TempDir {
    let tmp = TempDir::new().unwrap();
    let d = tmp.path();
    write_package(d);
    git(d, &["init", "-q"]);
    git(d, &["add", "-A"]);
    git(d, &["commit", "-q", "-m", "base"]);
    tmp
}

/// Replace `from` with `to` in the package's library (it must be there).
fn edit_lib(d: &Path, from: &str, to: &str) {
    let lib = d.join("src/lib.wj");
    let text = fs::read_to_string(&lib).unwrap();
    assert!(text.contains(from), "{from:?} not in the library");
    fs::write(&lib, text.replacen(from, to, 1)).unwrap();
}

/// Test names from `wj test --list --affected ARGS` (indented lines under each file header), and the whole output.
fn listed(dir: &Path, args: &[&str]) -> (BTreeSet<String>, String) {
    let mut all = vec!["test", "--list", "--affected"];
    all.extend_from_slice(args);
    let (out, err, code) = wj(dir, &all);
    assert_eq!(code, 0, "wj {all:?} failed:\n{out}{err}");
    let names = out
        .lines()
        .filter(|l| l.starts_with("    "))
        .map(|l| l.trim().to_string())
        .collect();
    (names, format!("{out}{err}"))
}

/// Test names the interpreter ran for `--affected ARGS` (`test <file>::<name> ... ok`), with the exit code and output.
fn interpreted(dir: &Path, args: &[&str]) -> (BTreeSet<String>, i32, String) {
    let mut all = vec!["test", "--interpret", "--affected"];
    all.extend_from_slice(args);
    let (out, err, code) = wj(dir, &all);
    let names = out
        .lines()
        .filter_map(|l| l.strip_prefix("test "))
        .filter_map(|l| {
            l.rsplit_once(" ... ")
                .map(|(n, _)| n.rsplit("::").next().unwrap_or(n).to_string())
        })
        .collect();
    (names, code, format!("{out}{err}"))
}

fn set(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|s| s.to_string()).collect()
}

fn every_test() -> BTreeSet<String> {
    set(&["test_area", "test_perimeter", "test_arithmetic"])
}

#[test]
fn an_edited_function_selects_the_tests_that_reach_it() {
    let pkg = repo();
    let d = pkg.path();
    edit_lib(d, "s.side * s.side", "s.side * s.side + 0");
    let (names, text) = listed(d, &[]);
    assert_eq!(names, set(&["test_area"]), "{text}");
    assert!(text.contains("1 of 3 test(s) selected"), "{text}");
    // the listing names the changed definition that pulled each test in
    assert!(text.contains("test_area: reaches area"), "{text}");
    // `--base` names the revision explicitly; the default is HEAD
    assert_eq!(listed(d, &["--base", "HEAD"]).0, set(&["test_area"]));
    let (ran, code, text) = interpreted(d, &[]);
    assert_eq!(ran, set(&["test_area"]), "{text}");
    assert_eq!(code, 0, "{text}");
}

#[test]
fn a_committed_change_is_selected_against_an_older_base() {
    let pkg = repo();
    let d = pkg.path();
    edit_lib(d, "4 * s.side", "s.side * 4");
    git(d, &["commit", "-q", "-am", "perimeter"]);
    // nothing changed since HEAD
    let (names, text) = listed(d, &[]);
    assert!(names.is_empty(), "{text}");
    assert!(text.contains("0 selected"), "{text}");
    // the commit before it: the perimeter edit
    assert_eq!(listed(d, &["--base", "HEAD~1"]).0, set(&["test_perimeter"]));
}

#[test]
fn a_planted_mutant_is_caught_by_the_selection() {
    let pkg = repo();
    let d = pkg.path();
    // flip the operator: test_area must be selected and go red
    edit_lib(d, "s.side * s.side", "s.side + s.side");
    let (ran, code, text) = interpreted(d, &[]);
    assert_eq!(ran, set(&["test_area"]), "{text}");
    assert_ne!(code, 0, "the mutant must fail the selected test:\n{text}");
}

#[test]
fn a_change_no_test_reaches_selects_none() {
    let pkg = repo();
    let d = pkg.path();
    edit_lib(d, "    0\n", "    1\n");
    let (names, text) = listed(d, &[]);
    assert!(names.is_empty(), "{text}");
    assert!(text.contains("0 selected"), "{text}");
    let (ran, code, text) = interpreted(d, &[]);
    assert!(ran.is_empty(), "{text}");
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("0 selected"), "{text}");
}

#[test]
fn a_comment_only_edit_selects_none() {
    let pkg = repo();
    let d = pkg.path();
    edit_lib(
        d,
        "pub fn area(s: Square) -> int {\n",
        "// the area of a square\npub fn area(s: Square) -> int {\n    // side squared\n",
    );
    let (names, text) = listed(d, &[]);
    assert!(names.is_empty(), "{text}");
    assert!(text.contains("0 selected"), "{text}");
}

#[test]
fn a_new_test_file_selects_its_tests() {
    let pkg = repo();
    let d = pkg.path();
    fs::write(
        d.join("tests/limit_test.wj"),
        "use shapes::LIMIT\n\n@test\nfn test_limit() {\n    assert_eq(LIMIT, 5)\n}\n",
    )
    .unwrap();
    assert_eq!(listed(d, &[]).0, set(&["test_limit"]));
}

/// `--affected` listed every test with `reason`, then ran every one of them (a reason printed over a run that skipped
/// tests fails here) and every doctest.
fn runs_everything(d: &Path, args: &[&str], reason: &str) {
    let (names, text) = listed(d, args);
    let mut want = every_test();
    if d.join("tests/limit_test.wj").exists() {
        want.insert("test_limit".into());
    }
    assert_eq!(names, want, "{text}");
    assert!(text.contains("running every test"), "{text}");
    assert!(text.contains(reason), "expected {reason:?} in:\n{text}");
    let (ran, code, text) = interpreted(d, args);
    assert_eq!(ran, want, "every test must run:\n{text}");
    assert_eq!(code, 0, "{text}");
    assert!(text.contains(&format!("{} passed", want.len())), "{text}");
    assert!(text.contains(reason), "expected {reason:?} in:\n{text}");
    assert!(text.contains("running every doctest"), "{text}");
    assert!(
        text.contains("doctest ") && text.contains("(pub fn double) ... ok"),
        "the doctest must run:\n{text}"
    );
}

#[test]
fn an_unknown_base_runs_every_test() {
    let pkg = repo();
    runs_everything(
        pkg.path(),
        &["--base", "no-such-rev"],
        "unknown base revision",
    );
    // an option-looking revision is never handed to git as an option
    runs_everything(pkg.path(), &["--base=--output=x"], "unknown base revision");
}

#[test]
fn a_changed_manifest_runs_every_test() {
    let pkg = repo();
    let d = pkg.path();
    fs::write(
        d.join("wj.toml"),
        "[package]\nname = \"shapes\"\nversion = \"0.1.1\"\n",
    )
    .unwrap();
    runs_everything(d, &[], "wj.toml is not a source of the tested programs");
}

#[test]
fn a_changed_constant_runs_every_test() {
    let pkg = repo();
    let d = pkg.path();
    edit_lib(d, "LIMIT: int = 5", "LIMIT: int = 6");
    runs_everything(d, &[], "the constant or static LIMIT changed");
}

#[test]
fn a_removed_definition_runs_every_test() {
    let pkg = repo();
    let d = pkg.path();
    edit_lib(d, "pub fn unused() -> int {\n    0\n}\n", "");
    runs_everything(d, &[], "unused was removed or renamed");
}

#[test]
fn a_change_outside_any_definition_runs_every_test() {
    let pkg = repo();
    let d = pkg.path();
    edit_lib(
        d,
        "\npub struct Square",
        "\nuse std::math\n\npub struct Square",
    );
    runs_everything(d, &[], "a change outside any definition");
}

#[test]
fn a_deleted_file_runs_every_test() {
    let pkg = repo();
    let d = pkg.path();
    fs::write(
        d.join("tests/extra_test.wj"),
        "@test\nfn test_extra() {\n    assert_eq(2, 2)\n}\n",
    )
    .unwrap();
    git(d, &["add", "-A"]);
    git(d, &["commit", "-q", "-m", "extra"]);
    fs::remove_file(d.join("tests/extra_test.wj")).unwrap();
    runs_everything(d, &[], "was deleted");
}

#[test]
fn outside_a_git_work_tree_runs_every_test() {
    let tmp = TempDir::new().unwrap();
    let d = tmp.path().join("pkg");
    write_package(&d);
    // stop git's search for a repository at the temp dir, whatever holds it
    let o = Command::new(WJ)
        .args(["test", "--list", "--affected"])
        .current_dir(&d)
        .env("GIT_CEILING_DIRECTORIES", tmp.path())
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    );
    assert_eq!(o.status.code(), Some(0), "{text}");
    assert!(text.contains("running every test"), "{text}");
    assert!(text.contains("not inside a git work tree"), "{text}");
    assert!(text.contains("3 test(s) in 2 file(s)"), "{text}");
    // and the run executes every test and every doctest
    let o = Command::new(WJ)
        .args(["test", "--interpret", "--affected"])
        .current_dir(&d)
        .env("GIT_CEILING_DIRECTORIES", tmp.path())
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    );
    assert_eq!(o.status.code(), Some(0), "{text}");
    for t in every_test() {
        assert!(
            text.contains(&format!("::{t} ... ok")),
            "{t} did not run:\n{text}"
        );
    }
    assert!(text.contains("3 passed"), "{text}");
    assert!(text.contains("running every doctest"), "{text}");
    assert!(text.contains("(pub fn double) ... ok"), "{text}");
}

#[test]
fn a_body_change_only_a_doctest_covers_fails_the_run() {
    // the review's probe: no test function calls `double`, only its doc example does; `n * 3` breaks the example
    let pkg = repo();
    let d = pkg.path();
    edit_lib(d, "n * 2", "n * 3");
    let (names, text) = listed(d, &[]);
    assert!(names.is_empty(), "no test function reaches double:\n{text}");
    for args in [
        &["test", "--affected"][..],
        &["test", "--interpret", "--affected"][..],
    ] {
        let (out, err, code) = wj(d, args);
        let text = format!("{out}{err}");
        assert_ne!(
            code, 0,
            "{args:?} must fail on the broken doc example:\n{text}"
        );
        assert!(text.contains("running every doctest"), "{text}");
        assert!(text.contains("(pub fn double) ... FAILED"), "{text}");
    }
    // plain `wj test` agrees
    let (out, err, code) = wj(d, &["test", "--interpret"]);
    assert_ne!(code, 0, "{out}{err}");
}

#[test]
fn a_doc_comment_only_edit_runs_the_doctests() {
    let pkg = repo();
    let d = pkg.path();
    // only the prose changes: no definition changes, yet the doctests run (and pass)
    edit_lib(d, "/// Doubles a number.", "/// Twice a number.");
    let (ran, code, text) = interpreted(d, &[]);
    assert!(ran.is_empty(), "{text}");
    assert_eq!(code, 0, "{text}");
    assert!(
        text.contains("(pub fn double) ... ok"),
        "the doctest must run:\n{text}"
    );
    // only the example changes, to a wrong expectation: the run fails
    let pkg = repo();
    let d = pkg.path();
    edit_lib(d, "double(2), 4", "double(2), 5");
    let (ran, code, text) = interpreted(d, &[]);
    assert!(ran.is_empty(), "{text}");
    assert_ne!(code, 0, "the broken example must fail the run:\n{text}");
    assert!(text.contains("(pub fn double) ... FAILED"), "{text}");
}

#[test]
fn a_clean_work_tree_runs_no_doctest() {
    let pkg = repo();
    let (ran, code, text) = interpreted(pkg.path(), &[]);
    assert!(ran.is_empty(), "{text}");
    assert_eq!(code, 0, "{text}");
    assert!(
        text.contains("no doctest runs: nothing changed since HEAD"),
        "{text}"
    );
    assert!(!text.contains("(pub fn double) ..."), "{text}");
}

#[test]
fn a_test_with_an_unresolved_call_always_runs() {
    let pkg = repo();
    let d = pkg.path();
    // `mystery` resolves to nothing the selection can see, so what the test reaches is unknown
    fs::write(
        d.join("tests/odd_test.wj"),
        "@test\nfn test_odd() {\n    assert_eq(mystery(), 1)\n}\n",
    )
    .unwrap();
    git(d, &["add", "-A"]);
    git(d, &["commit", "-q", "-m", "odd"]);
    edit_lib(d, "    0\n", "    1\n");
    let (names, text) = listed(d, &[]);
    assert_eq!(names, set(&["test_odd"]), "{text}");
    assert!(text.contains("test_odd: its reach is unknown"), "{text}");
}

/// A type with an inherent method, which a test reaches only through a glob `use` in its body.
const KINDS: &str = r#"
pub mod kinds {
    pub struct Thing {
        pub v: int,
    }

    impl Thing {
        pub fn make() -> int {
            11
        }
    }
}
"#;

#[test]
fn an_edit_to_a_method_reached_through_a_body_local_glob_selects_its_test() {
    // the review's probe: the resolver does not bind `use shapes::kinds::*`, so `Thing::make` must be resolved through
    // the glob's module; before, the test reached `Thing` but not `make`, and this edit selected nothing
    let pkg = repo();
    let d = pkg.path();
    let lib = fs::read_to_string(d.join("src/lib.wj")).unwrap();
    fs::write(d.join("src/lib.wj"), format!("{lib}{KINDS}")).unwrap();
    fs::write(
        d.join("tests/glob_test.wj"),
        "@test\nfn test_glob_assoc() {\n    use shapes::kinds::*\n    assert_eq(Thing::make(), 11)\n}\n",
    )
    .unwrap();
    git(d, &["add", "-A"]);
    git(d, &["commit", "-q", "-m", "kinds"]);
    edit_lib(d, "            11\n", "            12\n");
    let (names, text) = listed(d, &[]);
    assert_eq!(names, set(&["test_glob_assoc"]), "{text}");
    assert!(text.contains("test_glob_assoc: reaches"), "{text}");
    // and the selected test runs and goes red on the edit
    let (ran, code, text) = interpreted(d, &[]);
    assert_eq!(ran, set(&["test_glob_assoc"]), "{text}");
    assert_ne!(code, 0, "the edit must fail the selected test:\n{text}");
}

#[test]
fn a_shallow_clone_runs_every_test() {
    let pkg = repo();
    let d = pkg.path();
    edit_lib(d, "4 * s.side", "s.side * 4");
    git(d, &["commit", "-q", "-am", "second"]);
    let tmp = TempDir::new().unwrap();
    let clone = tmp.path().join("clone");
    let path = d.display().to_string().replace('\\', "/");
    let url = match path.strip_prefix('/') {
        Some(rest) => format!("file:///{rest}"),
        None => format!("file:///{path}"),
    };
    git(
        tmp.path(),
        &["clone", "-q", "--depth", "1", &url, clone.to_str().unwrap()],
    );
    runs_everything(&clone, &[], "shallow");
}

#[test]
fn affected_does_not_combine_with_reaching_or_doc_and_base_needs_it() {
    let pkg = repo();
    let d = pkg.path();
    // clap's own refusals: a conflict, and a flag that needs another (an unknown flag would also exit 2, so the
    // message is checked too)
    for (args, want) in [
        (
            &["test", "--affected", "--reaching", "area"][..],
            "cannot be used with",
        ),
        (&["test", "--affected", "--doc"][..], "cannot be used with"),
        (
            &["test", "--base", "HEAD"][..],
            "required arguments were not provided",
        ),
    ] {
        let (_, err, code) = wj(d, args);
        assert_eq!(code, 2, "{args:?}: {err}");
        assert!(err.contains(want), "{args:?}: {err}");
        assert!(!err.contains("unexpected argument"), "{args:?}: {err}");
    }
}
