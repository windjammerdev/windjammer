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
//! `std::process::command(program, args).cwd(dir).run()` runs a child with `dir` as its working directory, in the
//! interpreter and in the compiled program alike. The directory is an `fs.read` use under the project's grant (the
//! program is a `process` use), resolved like every other path: a directory outside the grant, or one that leaves it
//! through `..` or a symlink, is refused with the same capability error as `fs::read_dir` gives, at build time when it
//! is a literal and at run time when it is computed. With `.cwd`, a relative program path with a separator is refused.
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
        "use std::process\n\nfn main() {{\n    match process::command(\"{prog}\", {args}).cwd(\"{}\").run() {{\n        Ok(o) => println(o.stdout),\n        Err(e) => println(\"error: ${{e}}\"),\n    }}\n}}\n",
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
    let s = Scratch::new("command-cwd-interp");
    let (work, target) = (s.path().join("work"), s.path().join("target dir"));
    std::fs::create_dir_all(&work).unwrap();
    std::fs::create_dir_all(&target).unwrap();
    let o = interpreted(&work, &source(&target), &target);
    assert!(o.status.success(), "{}", text(&o));
    assert!(same_dir(&String::from_utf8_lossy(&o.stdout), &target), "child did not run in {}: {}", target.display(), text(&o));
}

#[test]
fn the_compiled_child_starts_in_the_given_directory() {
    let s = Scratch::new("command-cwd-compiled");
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
    let s = Scratch::new("command-cwd-denied");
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
        let s = Scratch::new("command-cwd-symlink");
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

fn program_source(dir: &Path, prog: &str) -> String {
    format!(
        "use std::process\n\nfn main() {{\n    match process::command(\"{prog}\", []).cwd(\"{}\").run() {{\n        Ok(o) => println(\"ran: ${{o.stdout}}\"),\n        Err(e) => println(\"error: ${{e}}\"),\n    }}\n}}\n",
        literal(dir)
    )
}

/// Interpreter run with `fs.read` for `granted` and `process` for exactly `prog`.
fn interpreted_program(work: &Path, src: &str, granted: &Path, prog: &str) -> Output {
    let main = work.join("main.wj");
    std::fs::write(&main, src).unwrap();
    let g = literal(granted);
    Command::new(WJ)
        .args(["run", "--interpret", "--allow", &format!("process={prog}")])
        .args(["--allow", &format!("fs.read={g}"), "--allow", &format!("fs.read={g}/**")])
        .arg(&main)
        .current_dir(work)
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap()
}

fn compiled_program(work: &Path, src: &str) -> Output {
    std::fs::write(work.join("prog.wj"), src).unwrap();
    Command::new(WJ).args(["run", "--compiled", "prog.wj"]).current_dir(work).stdin(std::process::Stdio::null()).output().unwrap()
}

/// A relative program with a separator would be looked up in `dir` (on Unix), a file the `process` grant never named,
/// so with `.cwd` both engines refuse it before anything starts, even when its exact text is granted. The planted
/// `dir/tool` must never run.
#[test]
fn a_relative_program_with_a_separator_is_refused_in_both_engines() {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let s = Scratch::new("command-cwd-relprog");
        let (work, target) = (s.path().join("work"), s.path().join("target"));
        std::fs::create_dir_all(&work).unwrap();
        std::fs::create_dir_all(target.join("sub")).unwrap();
        for tool in [target.join("tool"), target.join("sub/tool")] {
            std::fs::write(&tool, "#!/bin/sh\necho PLANTED\n").unwrap();
            std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        for prog in ["./tool", "sub/tool"] {
            let src = program_source(&target, prog);
            let i = interpreted_program(&work, &src, &target, prog);
            let c = compiled_program(&work, &src);
            for (engine, o) in [("interpreted", &i), ("compiled", &c)] {
                let t = text(o);
                assert!(t.contains("error:") && t.contains("absolute path"), "{engine} {prog}: {t}");
                assert!(!t.contains("PLANTED"), "{engine} {prog} ran the planted file: {t}");
            }
        }
    }
}

/// A bare PATH name and an absolute path stay allowed.
#[test]
fn a_bare_name_and_an_absolute_path_are_still_allowed() {
    #[cfg(unix)]
    {
        let s = Scratch::new("command-cwd-absprog");
        let (work, target) = (s.path().join("work"), s.path().join("target"));
        std::fs::create_dir_all(&work).unwrap();
        std::fs::create_dir_all(&target).unwrap();
        let abs = ["/bin/pwd", "/usr/bin/pwd"].into_iter().find(|p| Path::new(p).exists()).expect("an absolute pwd");
        for prog in ["pwd", abs] {
            let src = program_source(&target, prog);
            let i = interpreted_program(&work, &src, &target, prog);
            let c = compiled_program(&work, &src);
            for (engine, o) in [("interpreted", &i), ("compiled", &c)] {
                let t = text(o);
                assert!(t.contains("ran:"), "{engine} {prog}: {t}");
                let printed = String::from_utf8_lossy(&o.stdout).replace("ran:", "");
                assert!(same_dir(&printed, &target), "{engine} {prog}: {t}");
            }
        }
    }
}

fn project(main: &str, caps: &str) -> Scratch {
    let root = Scratch::new("command-cwd-project");
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::create_dir_all(root.join("data")).unwrap();
    std::fs::write(root.join("wj.toml"), format!("[package]\nname = \"p\"\nversion = \"0.1.0\"\n\n{caps}")).unwrap();
    std::fs::write(root.join("src/main.wj"), main).unwrap();
    root
}

const CAPS: &str = "[capabilities]\nprocess = [\"pwd\"]\nfs.read = [\"./data/**\"]\n";

/// A directory the analysis cannot see (a parameter), so the build installs the grant and the run checks it.
const COMPUTED_DIR_MAIN: &str = "use std::process\nfn at(d: string) -> string {\n    match process::command(\"pwd\", []).cwd(d).run() {\n        Ok(o) => o.stdout,\n        Err(e) => \"error: ${e}\",\n    }\n}\nfn main() {\n    println(at(\"data\"))\n}\n";

fn build(main: &str) -> (Output, String) {
    let p = project(main, CAPS);
    let o = Command::new(WJ).args(["build", "--no-cargo", "-o", "out", "."]).current_dir(&p).output().unwrap();
    let rs = std::fs::read_to_string(p.join("out/main.rs")).unwrap_or_default();
    (o, rs)
}

#[test]
fn the_compiled_build_refuses_a_directory_outside_the_grant() {
    let (o, rs) = build("use std::process\nfn main() {\n    let o = process::command(\"pwd\", []).cwd(\"/etc\").run()\n    println(o.unwrap().stdout)\n}\n");
    assert!(!o.status.success(), "{}", text(&o));
    assert!(text(&o).contains("WJ0041") && text(&o).contains("fs.read"), "{}", text(&o));
    assert!(rs.is_empty(), "no code is generated for a rejected program:\n{rs}");
}

#[test]
fn the_compiled_build_accepts_a_directory_inside_the_grant_and_guards_a_computed_one() {
    let (o, rs) = build("use std::process\nfn main() {\n    match process::command(\"pwd\", []).cwd(\"data\").run() {\n        Ok(o) => println(o.stdout),\n        Err(e) => println(\"error: ${e}\"),\n    }\n}\n");
    assert!(o.status.success(), "{}", text(&o));
    assert!(rs.contains(".cwd("), "{rs}");
    assert!(
        !rs.contains("caps::install"),
        "a directory proven inside the grant needs no guard:\n{rs}"
    );
    let (o, rs) = build(COMPUTED_DIR_MAIN);
    assert!(o.status.success(), "{}", text(&o));
    assert!(
        rs.contains("caps::install(") && rs.contains(r#"("fs.read", &["./data/**"])"#),
        "a computed directory installs the grant:\n{rs}"
    );
}

/// The compiled program checks a computed directory at run time: outside the grant it stops with the capability error
/// before the child starts (exit 126), inside the grant the child runs there. Fails if `ProcessCommand::run` stops
/// calling `caps::fs_read`, or if the analysis stops seeing `.cwd(dir)` (then no grant is installed and nothing checks).
#[cfg(unix)]
#[test]
fn a_computed_directory_outside_the_grant_is_refused_when_compiled() {
    let outside = Scratch::new("command-cwd-outside");
    let main = COMPUTED_DIR_MAIN.replace(
        "at(\"data\")",
        &format!("at(\"{}\")", literal(outside.path())),
    );
    let p = project(
        &main,
        "[capabilities]\nprocess = [\"pwd\"]\nfs.read = [\"./data\", \"./data/**\"]\n",
    );
    let o = Command::new(WJ)
        .args(["run", "--compiled", "."])
        .current_dir(&p)
        .env_remove("WJ_CAPS")
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    let t = text(&o);
    assert_eq!(o.status.code(), Some(126), "{t}");
    assert!(t.contains("capability denied: fs.read("), "{t}");
    assert!(
        !same_dir(&String::from_utf8_lossy(&o.stdout), outside.path()),
        "the child ran in the refused directory: {t}"
    );

    // control: the same program with a directory inside the grant runs the child there
    let p = project(
        COMPUTED_DIR_MAIN,
        "[capabilities]\nprocess = [\"pwd\"]\nfs.read = [\"./data\", \"./data/**\"]\n",
    );
    let o = Command::new(WJ)
        .args(["run", "--compiled", "."])
        .current_dir(&p)
        .env_remove("WJ_CAPS")
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", text(&o));
    assert!(
        same_dir(&String::from_utf8_lossy(&o.stdout), &p.join("data")),
        "{}",
        text(&o)
    );
}
