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
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

/// Red before the fix: the type mismatch was never checked, so the test ran, passed, and the exit status was 0.
#[test]
fn interpreted_test_with_a_type_mismatch_is_refused_with_the_checkers_diagnostic() {
    let (dir, out) =
        run_tests("@test\nfn test_mismatch() {\n    let x: int = \"s\"\n    assert_eq(1, 1)\n}\n");
    let all = text(&out);
    assert!(
        !out.status.success(),
        "a test file the checker refuses must fail the run:\n{all}"
    );
    assert!(
        all.contains("error[WJ0003]") && all.contains("mismatched types"),
        "the checker's diagnostic is printed:\n{all}"
    );
    assert!(
        !all.contains("test result: ok") && !all.contains("1 passed"),
        "no test ran:\n{all}"
    );
    // the same diagnostic `wj check` gives
    let check = Command::new(WJ)
        .arg("check")
        .arg(dir.path().join("prog_test.wj"))
        .env("NO_COLOR", "1")
        .output()
        .unwrap();
    assert!(
        !check.status.success() && text(&check).contains("error[WJ0003]"),
        "control: wj check refuses it too:\n{}",
        text(&check)
    );
}

/// Control: a valid test file still runs and passes.
#[test]
fn interpreted_test_the_checker_accepts_still_passes() {
    let (_dir, out) =
        run_tests("@test\nfn test_ok() {\n    let x: int = 2\n    assert_eq(x + 1, 3)\n}\n");
    let all = text(&out);
    assert!(out.status.success(), "a valid test file passes:\n{all}");
    assert!(!all.contains("error["), "no checker error:\n{all}");
}

fn package(test_src: &str) -> (TempDir, Output) {
    let dir = TempDir::new().unwrap();
    let files = [
        ("wj.toml", "[package]\nname = \"ipkg\"\nversion = \"0.1.0\"\nedition = \"2025\"\n\n[lib]\n\n[dependencies]\n"),
        ("src/lib.wj", "pub fn add(a: int, b: int) -> int { a + b }\n"),
        ("tests/x_test.wj", test_src),
    ];
    for (rel, text) in files {
        let p = dir.path().join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
    let out = Command::new(WJ)
        .args(["test", "--interpret"])
        .current_dir(dir.path())
        .env("NO_COLOR", "1")
        .env_remove("WJ_AGENT")
        .output()
        .unwrap();
    (dir, out)
}

/// The checker sees the program the runner loads: `use crate::add` in `tests/` binds to `src/lib.wj`. Red if the test
/// file were checked as a lone script (WJ0006 on `crate::add`).
#[test]
fn package_test_importing_from_the_crate_root_passes_the_checker() {
    let (_dir, out) =
        package("use crate::add\n\n@test\nfn test_add() {\n    assert_eq(add(1, 2), 3)\n}\n");
    let all = text(&out);
    assert!(
        out.status.success() && all.contains("1 passed"),
        "a valid package test passes:\n{all}"
    );
    assert!(!all.contains("error["), "no checker error:\n{all}");
}

/// The same package with a type error in the test file is refused with the checker's WJ0003. Red before the fix (the
/// interpreted run never checked it).
#[test]
fn package_test_with_a_type_error_is_refused() {
    let (_dir, out) = package("use crate::add\n\n@test\nfn test_add() {\n    let x: int = \"s\"\n    assert_eq(add(1, 2), 3)\n}\n");
    let all = text(&out);
    assert!(!out.status.success(), "the run fails:\n{all}");
    assert!(
        all.contains("error[WJ0003]") && all.contains("mismatched types"),
        "the checker's diagnostic:\n{all}"
    );
    assert!(!all.contains("1 passed"), "no test ran:\n{all}");
}

/// The static capability pass resolves a relative path against the manifest's directory, as the runtime does, not the
/// directory `wj` was started in: `here.txt` is inside the grant `./*.txt` of `proj/wj.toml` from any directory.
/// Red before the fix: WJ0041 stopped the run before the test ran, resolving `here.txt` against the starting directory.
#[test]
fn a_grant_the_runtime_allows_does_not_stop_the_run_from_another_directory() {
    let dir = TempDir::new().unwrap();
    let project = dir.path().join("proj");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(project.join("wj.toml"), "[package]\nname = \"g\"\nversion = \"0.1.0\"\n\n[capabilities]\nfs.write = [\"./*.txt\"]\n").unwrap();
    std::fs::write(project.join("g_test.wj"), "use std::fs\n\n@test\nfn test_write() {\n    assert(fs::write(\"here.txt\", \"x\").is_ok())\n}\n").unwrap();
    let out = Command::new(WJ)
        .args(["test", "--interpret", "proj"])
        .current_dir(dir.path())
        .env("NO_COLOR", "1")
        .env_remove("WJ_AGENT")
        .output()
        .unwrap();
    let all = text(&out);
    assert!(
        out.status.success(),
        "the grant holds in the project directory:\n{all}"
    );
    assert!(!all.contains("WJ0041"), "no static capability stop:\n{all}");
    assert!(
        project.join("here.txt").exists(),
        "the test ran in the project directory:\n{all}"
    );
}

/// A project `proj` under a scratch directory, with one test that writes `target`; the grant is `fs.write = ["./*.txt"]`.
fn grant_project(target: &str) -> (TempDir, std::path::PathBuf) {
    let dir = TempDir::new().unwrap();
    let project = dir.path().join("proj");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(project.join("wj.toml"), "[package]\nname = \"g\"\nversion = \"0.1.0\"\n\n[capabilities]\nfs.write = [\"./*.txt\"]\n").unwrap();
    let src = format!("use std::fs\n\n@test\nfn test_write() {{\n    assert(fs::write(\"{target}\", \"x\").is_ok())\n}}\n");
    std::fs::write(project.join("g_test.wj"), src).unwrap();
    (dir, project)
}

/// `wj <args>` from `dir`, the directory the project is not in.
fn wj_from(dir: &std::path::Path, args: &[&str]) -> Output {
    Command::new(WJ)
        .args(args)
        .current_dir(dir)
        .env("NO_COLOR", "1")
        .env_remove("WJ_AGENT")
        .output()
        .unwrap()
}

/// One verdict, from the static pass and from the interpreted test run, whatever the directory `wj` starts in: a
/// relative path the grant allows passes both and the file lands in the project; the static pass and the run agree.
#[test]
fn static_pass_and_interpreted_run_agree_on_an_allowed_relative_path_from_another_directory() {
    let (dir, project) = grant_project("here.txt");
    let check = wj_from(dir.path(), &["check", "proj"]);
    assert!(
        check.status.success() && !text(&check).contains("WJ0041"),
        "wj check proj from another directory:\n{}",
        text(&check)
    );
    let run = wj_from(dir.path(), &["test", "--interpret", "proj"]);
    assert!(
        run.status.success() && !text(&run).contains("WJ0041"),
        "wj test --interpret proj:\n{}",
        text(&run)
    );
    assert!(
        project.join("here.txt").exists(),
        "the test wrote into the project:\n{}",
        text(&run)
    );
    assert!(
        !dir.path().join("here.txt").exists(),
        "and not into the starting directory"
    );
}

/// A relative path outside the grant (`sub/` is a second level, `./*.txt` is one) is refused by the static pass with
/// WJ0041 from another directory, and `wj test --interpret` refuses too and writes nothing.
#[test]
fn static_pass_and_interpreted_run_agree_on_a_refused_relative_path_from_another_directory() {
    let (dir, project) = grant_project("sub/here.txt");
    std::fs::create_dir_all(project.join("sub")).unwrap();
    let check = wj_from(dir.path(), &["check", "proj"]);
    assert!(
        !check.status.success() && text(&check).contains("WJ0041"),
        "wj check proj refuses with WJ0041:\n{}",
        text(&check)
    );
    let run = wj_from(dir.path(), &["test", "--interpret", "proj"]);
    assert!(
        !run.status.success() && text(&run).contains("WJ0041"),
        "wj test --interpret proj refuses with WJ0041:\n{}",
        text(&run)
    );
    assert!(
        !project.join("sub/here.txt").exists() && !dir.path().join("sub/here.txt").exists(),
        "nothing was written"
    );
    // the same verdict from the project's own directory
    let inside = wj_from(&project, &["check", "."]);
    assert!(
        !inside.status.success() && text(&inside).contains("WJ0041"),
        "from inside the project:\n{}",
        text(&inside)
    );
}

/// The same two verdicts from a subfolder of the project (`proj/src`): the base is the manifest directory, not the
/// directory inside the project the process runs in. Allowed: both pass and the file lands in the project directory,
/// not in `src/`. Refused: the static pass says WJ0041 from the subfolder.
#[test]
fn static_pass_and_interpreted_run_agree_from_a_subfolder_of_the_project() {
    let (_dir, project) = grant_project("here.txt");
    let sub = project.join("src");
    std::fs::create_dir_all(&sub).unwrap();
    let check = wj_from(&sub, &["check", ".."]);
    assert!(
        check.status.success() && !text(&check).contains("WJ0041"),
        "wj check .. from proj/src:\n{}",
        text(&check)
    );
    let run = wj_from(&sub, &["test", "--interpret", ".."]);
    assert!(
        run.status.success() && !text(&run).contains("WJ0041"),
        "wj test --interpret .. from proj/src:\n{}",
        text(&run)
    );
    assert!(
        project.join("here.txt").exists(),
        "written in the manifest directory:\n{}",
        text(&run)
    );
    assert!(
        !sub.join("here.txt").exists(),
        "not in the subfolder the process ran in"
    );

    let (_dir2, project2) = grant_project("sub/here.txt");
    let sub2 = project2.join("src");
    std::fs::create_dir_all(&sub2).unwrap();
    std::fs::create_dir_all(project2.join("sub")).unwrap();
    let check = wj_from(&sub2, &["check", ".."]);
    assert!(
        !check.status.success() && text(&check).contains("WJ0041"),
        "wj check .. refuses:\n{}",
        text(&check)
    );
    let run = wj_from(&sub2, &["test", "--interpret", ".."]);
    assert!(
        !run.status.success() && text(&run).contains("WJ0041"),
        "wj test --interpret .. refuses:\n{}",
        text(&run)
    );
    assert!(
        !project2.join("sub/here.txt").exists() && !sub2.join("sub/here.txt").exists(),
        "nothing written"
    );
}

/// `wj run --interpret` of a project's entry: from the parent directory and from `proj/tests`, a relative path the grant
/// allows is written in the project directory; a refused one stops with WJ0041, and nothing is written.
#[test]
fn wj_run_interpret_resolves_relative_paths_against_the_manifest_directory() {
    for (target, allowed) in [("here.txt", true), ("sub/here.txt", false)] {
        let dir = TempDir::new().unwrap();
        let project = dir.path().join("proj");
        std::fs::create_dir_all(project.join("tests")).unwrap();
        std::fs::create_dir_all(project.join("sub")).unwrap();
        std::fs::write(project.join("wj.toml"), "[package]\nname = \"g\"\nversion = \"0.1.0\"\n\n[capabilities]\nfs.write = [\"./*.txt\"]\n").unwrap();
        std::fs::write(
            project.join("main.wj"),
            format!("use std::fs\n\nfn main() {{\n    fs::write(\"{target}\", \"x\")\n}}\n"),
        )
        .unwrap();
        for (cwd, entry) in [
            (dir.path().to_path_buf(), "proj/main.wj"),
            (project.join("tests"), "../main.wj"),
        ] {
            let _ = std::fs::remove_file(project.join(target));
            let out = wj_from(&cwd, &["run", "--interpret", entry]);
            let all = text(&out);
            if allowed {
                assert!(
                    out.status.success() && !all.contains("WJ0041"),
                    "{target} from {}:\n{all}",
                    cwd.display()
                );
                assert!(
                    project.join(target).exists(),
                    "written in the project directory from {}:\n{all}",
                    cwd.display()
                );
                assert!(!cwd.join(target).exists(), "not in the starting directory");
            } else {
                assert!(
                    !out.status.success() && all.contains("WJ0041"),
                    "{target} from {}:\n{all}",
                    cwd.display()
                );
                assert!(!project.join(target).exists(), "nothing written");
            }
        }
    }
}

/// A project with `fs.read` and `fs.write` granted for `./**`, and `main.wj` as given.
fn run_project(main: &str) -> (TempDir, std::path::PathBuf) {
    let dir = TempDir::new().unwrap();
    let project = dir.path().join("proj");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(project.join("wj.toml"), "[package]\nname = \"g\"\nversion = \"0.1.0\"\n\n[capabilities]\nfs.read = [\"./**\"]\nfs.write = [\"./**\"]\n").unwrap();
    std::fs::write(project.join("main.wj"), main).unwrap();
    (dir, project)
}

/// A database opened by a relative name is created in the project directory, the base its grant is decided against, and
/// not in the directory `wj` was started in. Red before: the file was created in the starting directory.
#[test]
fn a_relative_database_is_created_in_the_project_directory() {
    let (dir, project) = run_project("use std::db\n\nfn main() {\n    match db::connect(\"app.db?mode=rwc\") {\n        Ok(_) => println(\"opened\"),\n        Err(e) => println(\"failed ${e}\"),\n    }\n}\n");
    let out = wj_from(dir.path(), &["run", "--interpret", "proj/main.wj"]);
    let all = text(&out);
    assert!(out.status.success() && all.contains("opened"), "{all}");
    assert!(
        project.join("app.db").exists(),
        "created in the project:\n{all}"
    );
    assert!(
        !dir.path().join("app.db").exists(),
        "nothing in the starting directory"
    );
}

/// `path::exists` decides a relative name where `fs::exists` does: in the project directory, so a marker that exists only
/// in the starting directory is not seen.
#[test]
fn path_exists_looks_in_the_project_directory() {
    let (dir, project) = run_project("use std::fs\nuse std::path\n\nfn main() {\n    println(\"path=${path::exists(\"marker.txt\")} fs=${fs::exists(\"marker.txt\")}\")\n}\n");
    std::fs::write(dir.path().join("marker.txt"), "x").unwrap();
    let out = wj_from(dir.path(), &["run", "--interpret", "proj/main.wj"]);
    let all = text(&out);
    assert!(
        out.status.success() && all.contains("path=false fs=false"),
        "marker in the parent only:\n{all}"
    );
    std::fs::write(project.join("marker.txt"), "x").unwrap();
    let out = wj_from(dir.path(), &["run", "--interpret", "proj/main.wj"]);
    assert!(
        text(&out).contains("path=true fs=true"),
        "marker in the project:\n{}",
        text(&out)
    );
}

/// A lone file (no manifest) with `--allow fs.read=./**`, run from another directory: the base of a relative name is the
/// program's directory, which is not inside the grant (the entry's directory), so the read is refused.
#[test]
fn a_lone_file_run_from_elsewhere_cannot_read_outside_its_grant_directory() {
    let dir = TempDir::new().unwrap();
    std::fs::create_dir_all(dir.path().join("lone")).unwrap();
    std::fs::write(
        dir.path().join("lone/main.wj"),
        "use std::fs\n\nfn main() {\n    println(\"result:${fs::exists(\"data.txt\")}\")\n}\n",
    )
    .unwrap();
    std::fs::write(dir.path().join("data.txt"), "x").unwrap();
    let out = wj_from(
        dir.path(),
        &[
            "run",
            "--interpret",
            "--allow",
            "fs.read=./**",
            "lone/main.wj",
        ],
    );
    let all = text(&out);
    assert!(
        !out.status.success()
            && all.contains("capability denied")
            // the diagnostic echoes the source line, so look for the printed values, not the literal
            && !all.contains("result:true")
            && !all.contains("result:false"),
        "{all}"
    );
}

/// The base does not depend on the enforcement mode: with capability enforcement off, a project's relative path still
/// means the project directory.
#[test]
fn the_project_directory_is_the_base_with_enforcement_off() {
    let (dir, project) = run_project("use std::fs\n\nfn main() {\n    println(\"ok=${fs::write(\"here.txt\", \"x\").is_ok()}\")\n}\n");
    let out = wj_from(
        dir.path(),
        &["run", "--interpret", "--caps", "off", "proj/main.wj"],
    );
    let all = text(&out);
    assert!(out.status.success() && all.contains("ok=true"), "{all}");
    assert!(
        project.join("here.txt").exists(),
        "written in the project directory:\n{all}"
    );
    assert!(
        !dir.path().join("here.txt").exists(),
        "not in the starting directory"
    );
}

/// Pin: an interpreted project run started elsewhere reports the manifest directory from `fs::current_dir()` and reads a
/// relative path from under it (compiled builds still use the process working directory; aligning them is separate design work). Red if
/// `run_entry` stops setting the program's directory.
#[test]
fn an_interpreted_project_run_has_the_manifest_directory_as_its_working_directory() {
    let (dir, project) = run_project("use std::fs\n\nfn main() {\n    match fs::current_dir() {\n        Ok(d) => println(\"cwd=${d}\"),\n        Err(e) => println(\"err ${e}\"),\n    }\n    println(\"input=${fs::read_to_string(\"input.txt\").unwrap()}\")\n}\n");
    std::fs::write(project.join("input.txt"), "from-project").unwrap();
    let out = wj_from(dir.path(), &["run", "--interpret", "proj/main.wj"]);
    let all = text(&out);
    let root = std::fs::canonicalize(&project).unwrap();
    assert!(
        out.status.success() && all.contains(&format!("cwd={}", root.display())),
        "{all}"
    );
    assert!(all.contains("input=from-project"), "{all}");
}

/// An empty database name stays out of the rebase, like `:memory:`: it still opens in a project run.
#[test]
fn an_empty_database_name_still_opens_in_a_project_run() {
    let (dir, project) = run_project("use std::db\n\nfn main() {\n    match db::connect(\"\") {\n        Ok(_) => println(\"opened\"),\n        Err(e) => println(\"failed ${e}\"),\n    }\n}\n");
    let out = wj_from(dir.path(), &["run", "--interpret", "proj/main.wj"]);
    let all = text(&out);
    assert!(out.status.success() && all.contains("opened"), "{all}");
    // the compiler's own cache directory is not a database the program made
    let made: Vec<String> = std::fs::read_dir(&project)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| !["wj.toml", "main.wj", ".wj-cache"].contains(&n.as_str()))
        .collect();
    assert!(
        made.is_empty(),
        "no file created in the project: {made:?}\n{all}"
    );
}
