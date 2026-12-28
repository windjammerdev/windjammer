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
    feature = "codegen_tests",
))]
//! `std::process::run_in_dir(dir, program, args)` runs a child with `dir` as its working directory, in the
//! interpreter and in the compiled program alike. The directory is an `fs.read` use under the project's grant (the
//! program is a `process` use), resolved like every other path: a directory outside the grant, or one that leaves it
//! through `..`, is refused with the same capability error as `fs::read_dir` gives.
//!
//! The oracle is the operating system: the child prints its own working directory (`pwd`, or `cmd /c cd`), and the
//! test compares the canonical form of that text with the canonical form of the directory it created.

#[path = "common/scratch.rs"]
mod scratch;

use scratch::Scratch;
use std::path::Path;
use std::process::{Command, Output};

const WJ: &str = env!("CARGO_BIN_EXE_wj");

#[cfg(windows)]
const PROGRAM: (&str, &str) = ("cmd", "[\"/c\", \"cd\"]");
#[cfg(not(windows))]
const PROGRAM: (&str, &str) = ("pwd", "[]");

fn literal(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/")
}

fn source(dir: &Path) -> String {
    let (prog, args) = PROGRAM;
    format!(
        "use std::process\n\nfn main() {{\n    match process::run_in_dir(\"{}\", \"{prog}\", {args}) {{\n        Ok(out) => println(out),\n        Err(e) => println(\"error: ${{e}}\"),\n    }}\n}}\n",
        literal(dir)
    )
}

fn text(o: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
}

fn same_dir(printed: &str, want: &Path) -> bool {
    match std::fs::canonicalize(printed.trim()) {
        Ok(got) => got == std::fs::canonicalize(want).unwrap(),
        Err(_) => false,
    }
}

/// Run the program in the interpreter with `fs.read` granted for `granted` and `process` for the test program.
fn interpreted(work: &Path, src: &str, granted: &Path) -> Output {
    let main = work.join("main.wj");
    std::fs::write(&main, src).unwrap();
    let g = literal(granted);
    Command::new(WJ)
        .args(["run", "--interpret", "--allow", &format!("process={}", PROGRAM.0)])
        .args(["--allow", &format!("fs.read={g}"), "--allow", &format!("fs.read={g}/**")])
        .arg(&main)
        .current_dir(work)
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap()
}

#[test]
fn the_interpreted_child_starts_in_the_given_directory() {
    let s = Scratch::new("run-in-dir-interp");
    let (work, target) = (s.path().join("work"), s.path().join("target dir"));
    std::fs::create_dir_all(&work).unwrap();
    std::fs::create_dir_all(&target).unwrap();
    let o = interpreted(&work, &source(&target), &target);
    assert!(o.status.success(), "{}", text(&o));
    assert!(same_dir(&String::from_utf8_lossy(&o.stdout), &target), "child did not run in {}: {}", target.display(), text(&o));
}

#[test]
fn the_compiled_child_starts_in_the_given_directory() {
    let s = Scratch::new("run-in-dir-compiled");
    let (work, target) = (s.path().join("work"), s.path().join("target dir"));
    std::fs::create_dir_all(&work).unwrap();
    std::fs::create_dir_all(&target).unwrap();
    std::fs::write(work.join("prog.wj"), source(&target)).unwrap();
    let o = Command::new(WJ).args(["run", "--compiled", "prog.wj"]).current_dir(&work).stdin(std::process::Stdio::null()).output().unwrap();
    assert!(o.status.success(), "{}", text(&o));
    assert!(same_dir(&String::from_utf8_lossy(&o.stdout), &target), "child did not run in {}: {}", target.display(), text(&o));
    // both engines print the same bytes
    let i = interpreted(&work, &source(&target), &target);
    assert_eq!(String::from_utf8_lossy(&o.stdout).trim(), String::from_utf8_lossy(&i.stdout).trim());
}

#[test]
fn a_directory_outside_the_fs_read_grant_is_refused_when_interpreted() {
    let s = Scratch::new("run-in-dir-denied");
    let (work, allowed, denied) = (s.path().join("work"), s.path().join("allowed"), s.path().join("denied"));
    for d in [&work, &allowed, &denied] {
        std::fs::create_dir_all(d).unwrap();
    }
    // a plain outside directory, and one reached through `..` from inside the grant
    let through_dotdot = allowed.join("..").join("denied");
    for dir in [denied.clone(), through_dotdot] {
        let o = interpreted(&work, &source(&dir), &allowed);
        let t = text(&o);
        assert_eq!(o.status.code(), Some(126), "{t}");
        assert!(t.contains("capability denied: fs.read("), "{t}");
        assert!(!same_dir(&String::from_utf8_lossy(&o.stdout), &denied), "the child ran in the refused directory: {t}");
    }
}

#[test]
fn a_directory_that_leaves_the_grant_through_a_symlink_is_refused_when_interpreted() {
    #[cfg(unix)]
    {
        let s = Scratch::new("run-in-dir-symlink");
        let (work, allowed, denied) = (s.path().join("work"), s.path().join("allowed"), s.path().join("denied"));
        for d in [&work, &allowed, &denied] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::os::unix::fs::symlink(&denied, allowed.join("link")).unwrap();
        let o = interpreted(&work, &source(&allowed.join("link")), &allowed);
        let t = text(&o);
        assert_eq!(o.status.code(), Some(126), "{t}");
        assert!(t.contains("capability denied: fs.read("), "{t}");
    }
}

fn project(main: &str, caps: &str) -> Scratch {
    let root = Scratch::new("run-in-dir-project");
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::create_dir_all(root.join("data")).unwrap();
    std::fs::write(root.join("wj.toml"), format!("[package]\nname = \"p\"\nversion = \"0.1.0\"\n\n{caps}")).unwrap();
    std::fs::write(root.join("src/main.wj"), main).unwrap();
    root
}

const CAPS: &str = "[capabilities]\nprocess = [\"pwd\"]\nfs.read = [\"./data/**\"]\n";

fn build(main: &str) -> (Output, String) {
    let p = project(main, CAPS);
    let o = Command::new(WJ).args(["build", "--no-cargo", "-o", "out", "."]).current_dir(&p).output().unwrap();
    let rs = std::fs::read_to_string(p.join("out/main.rs")).unwrap_or_default();
    (o, rs)
}

#[test]
fn the_compiled_build_refuses_a_directory_outside_the_grant() {
    let (o, rs) = build("use std::process\nfn main() {\n    println(process::run_in_dir(\"/etc\", \"pwd\", []).unwrap_or(\"\"))\n}\n");
    assert!(!o.status.success(), "{}", text(&o));
    assert!(text(&o).contains("WJ0041") && text(&o).contains("fs.read"), "{}", text(&o));
    assert!(rs.is_empty(), "no code is generated for a rejected program:\n{rs}");
}

#[test]
fn the_compiled_build_accepts_a_directory_inside_the_grant_and_guards_a_computed_one() {
    let (o, rs) = build("use std::process\nfn main() {\n    println(process::run_in_dir(\"data\", \"pwd\", []).unwrap_or(\"\"))\n}\n");
    assert!(o.status.success(), "{}", text(&o));
    assert!(rs.contains("process::run_in_dir("), "{rs}");
    assert!(!rs.contains("caps::install"), "a directory proven inside the grant needs no guard:\n{rs}");
    let (o, rs) = build("use std::process\nfn at(d: string) -> string {\n    process::run_in_dir(d, \"pwd\", []).unwrap_or(\"\")\n}\nfn main() {\n    println(at(\"data\"))\n}\n");
    assert!(o.status.success(), "{}", text(&o));
    assert!(rs.contains("caps::install(") && rs.contains(r#"("fs.read", &["./data/**"])"#), "a computed directory installs the grant:\n{rs}");
}
