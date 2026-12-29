//! `use Enum::Variant` binds the variant by its declaration, in both interpreter engines.
//!
//! Bug: `enum C { C(int) }` followed by `use C::C` hung `wj run --interpret` while `wj check` passed. The variant
//! import was kept as the text path `C::C` and read again in the importing module, where `C` is the import itself:
//! `C::C::C`, `C::C::C::C`, and so on without end. The resolver had the same self-reference: a `use` took the head of
//! its own path from the name it binds, so an outside `use log::log` was bound to `log::log::log`.
//!
//! Every program runs in a child process with a hard deadline, so a hang fails its test instead of stalling the suite.
//! Mutants that must turn each test red:
//! - `variant_named_like_its_enum_*`, `unit_variant_named_like_its_enum_*`: bind a variant import as the text path
//!   again (`Import::Item(m, format!("{}::{}", e.name, d.name))` in `import_for`, `src/interpreter/project.rs`).
//! - `unit_variant_named_like_its_enum_*`: `Import::Variant(..) => Ok(None)` in `follow_import`
//!   (`src/interpreter/call.rs`).
//! - `enum_glob_import_*`: look the glob's names up as a module scope before taking the enum's variants in
//!   `bind_glob` (`src/interpreter/project.rs`): the lookup panics on an enum.
//! - `body_local_variant_import_*`: force `variant = None` in `register_use` (`src/interpreter/loader.rs`).
//! - `enum_glob_import_*`: drop the `resolve_own_use` declaration skip in `missing_module_imports`
//!   (`src/check/project.rs`): `wj check` refuses `use C::*` with WJ0006.
//! - `glob_import_of_undeclared_name_still_refused`: skip every single-segment use there, declared or not.
//! - `outside_use_binds_its_written_path_once`: drop the `resolving: vec![(module, index)]` seed in
//!   `Collected::resolve_own_use` (`src/resolve/lookup.rs`).

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const DEADLINE: Duration = Duration::from_secs(20);

fn wj_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_wj"))
}

struct Ran {
    ok: bool,
    stdout: String,
    stderr: String,
}

/// Run `wj args...` in `dir` and wait at most [`DEADLINE`]; a child still running then is killed and the test fails.
fn run_within(dir: &Path, args: &[&str]) -> Ran {
    let wj = wj_bin();
    assert!(wj.is_file(), "wj binary missing at {}", wj.display());
    let start = Instant::now();
    let mut child = Command::new(&wj)
        .args(args)
        .current_dir(dir)
        .env_remove("WJ_AGENT")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn wj");
    loop {
        match child.try_wait().expect("try_wait") {
            Some(status) => {
                let mut stdout = String::new();
                let mut stderr = String::new();
                if let Some(mut out) = child.stdout.take() {
                    let _ = out.read_to_string(&mut stdout);
                }
                if let Some(mut err) = child.stderr.take() {
                    let _ = err.read_to_string(&mut stderr);
                }
                return Ran {
                    ok: status.success(),
                    stdout,
                    stderr,
                };
            }
            None if start.elapsed() > DEADLINE => {
                let _ = child.kill();
                let _ = child.wait();
                panic!(
                    "HANG: `wj {}` still running after {DEADLINE:?}",
                    args.join(" ")
                );
            }
            None => std::thread::sleep(Duration::from_millis(50)),
        }
    }
}

fn write_program(src: &str) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("tempdir");
    let file = dir.path().join("main.wj");
    std::fs::write(&file, src).expect("write program");
    (dir, file)
}

/// `wj check` accepts the program and both engines print `expected`.
fn runs_in_both_engines(src: &str, expected: &str) {
    let (dir, file) = write_program(src);
    let path = file.to_str().unwrap();
    let check = run_within(dir.path(), &["check", path]);
    assert!(
        check.ok,
        "wj check refused:\n{}{}",
        check.stdout, check.stderr
    );
    for engine in ["resolved", "walker"] {
        let ran = run_within(
            dir.path(),
            &["run", "--interpret", "--engine", engine, path],
        );
        assert!(
            ran.ok,
            "--engine {engine} failed:\n{}{}",
            ran.stdout, ran.stderr
        );
        assert_eq!(
            ran.stdout.trim(),
            expected,
            "--engine {engine} printed the wrong output (stderr: {})",
            ran.stderr
        );
    }
}

#[test]
fn variant_named_like_its_enum_runs_in_both_engines() {
    runs_in_both_engines(
        r#"enum C { C(int) }
use C::C
fn main() {
    let x = C(3)
    let y = C::C(4)
    match x { C(n) => println("${n}") }
    match y { C::C(n) => println("${n}") }
}
"#,
        "3\n4",
    );
}

#[test]
fn unit_variant_named_like_its_enum_runs_in_both_engines() {
    runs_in_both_engines(
        r#"enum U { U, V }
use U::U
fn main() {
    let x = U
    match x {
        U::U => println("unit"),
        U::V => println("other"),
    }
}
"#,
        "unit",
    );
}

#[test]
fn enum_glob_import_binds_variants_in_both_engines() {
    runs_in_both_engines(
        r#"enum C { C(int) }
enum E { A(int), B }
use C::*
use E::*
fn main() {
    let x = C(5)
    match x { C(n) => println("${n}") }
    match A(6) {
        A(n) => println("${n}"),
        B => println("b"),
    }
}
"#,
        "5\n6",
    );
}

#[test]
fn body_local_variant_import_runs_in_both_engines() {
    runs_in_both_engines(
        r#"enum C { C(int) }
enum E { A(int) }
fn main() {
    use C::C
    use E::A
    let x = C(7)
    match x { C(n) => println("${n}") }
    match A(8) { A(n) => println("${n}") }
}
"#,
        "7\n8",
    );
}

/// An outside `use log::log` binds the written path `log::log`: the interpreter names exactly that path when it has no
/// such function, never one with a segment doubled.
#[test]
fn outside_use_binds_its_written_path_once() {
    let (dir, file) = write_program(
        r#"use log::log
fn main() {
    log("x")
}
"#,
    );
    let path = file.to_str().unwrap();
    for engine in ["resolved", "walker"] {
        let ran = run_within(
            dir.path(),
            &["run", "--interpret", "--engine", engine, path],
        );
        assert!(
            !ran.ok,
            "--engine {engine}: an outside crate the interpreter does not serve must not run"
        );
        assert!(
            ran.stderr.contains("`log::log` is not implemented"),
            "--engine {engine}: expected the binding `log::log`:\n{}",
            ran.stderr
        );
        assert!(
            !ran.stderr.contains("log::log::log"),
            "--engine {engine}: a segment doubled:\n{}",
            ran.stderr
        );
    }
}

/// The declaration skip in `missing_module_imports` keeps refusing a glob of a name nothing declares.
#[test]
fn glob_import_of_undeclared_name_still_refused() {
    let (dir, file) = write_program(
        r#"use Missing::*
fn main() {
    println("x")
}
"#,
    );
    let path = file.to_str().unwrap();
    let check = run_within(dir.path(), &["check", path]);
    assert!(
        !check.ok,
        "wj check accepted `use Missing::*` with no such declaration"
    );
    let all = format!("{}{}", check.stdout, check.stderr);
    assert!(
        all.contains("WJ0006") && all.contains("Missing"),
        "expected WJ0006 for `Missing`:\n{all}"
    );
}
