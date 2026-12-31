//! An interpreted program never changes the working directory of the process that runs it. The directory is
//! process-wide: a program calling `fs::set_current_dir` inside a test binary used to pull it from under every
//! parallel test ("Could not locate working directory"). The program keeps its own directory (relative paths,
//! `current_dir`, spawned processes follow it); the host keeps its own. A sampler thread watches the host directory
//! while programs run beside a compile job; the sampler is itself checked against a real chdir (mutation control).

#[path = "common/scratch.rs"]
mod scratch;
use scratch::Scratch;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use windjammer::interpreter::Interpreter;

/// A path spelled for a Windjammer string literal: `\` starts an escape there (`C:\Users` would lose its separators
/// and `fs::set_current_dir` would fail), and Windows accepts `/` everywhere.
fn wj_path_literal(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/")
}

fn run_program(dir: &Path, src: &str) -> String {
    let file = dir.join("prog.wj");
    std::fs::write(&file, src.replace("{DIR}", &wj_path_literal(dir))).unwrap();
    let mut it = Interpreter::new_capturing();
    it.load_program_at(&file).expect("loads");
    it.call_main().expect("runs");
    it.get_output()
}

/// Runs `f` while a thread samples the process working directory; `true` when it never moved from `home`.
fn cwd_held_during(home: &Path, f: impl FnOnce()) -> bool {
    let stop = Arc::new(AtomicBool::new(false));
    let moved = Arc::new(AtomicBool::new(false));
    let (s, m, h) = (stop.clone(), moved.clone(), home.to_path_buf());
    let watcher = std::thread::spawn(move || {
        while !s.load(Ordering::Relaxed) {
            if std::env::current_dir().ok().as_deref() != Some(h.as_path()) {
                m.store(true, Ordering::Relaxed);
            }
            std::thread::yield_now();
        }
    });
    f();
    stop.store(true, Ordering::Relaxed);
    watcher.join().unwrap();
    !moved.load(Ordering::Relaxed)
}

const CHDIR_PROGRAM: &str = "use std::fs\n\nfn main() {\n    let r = fs::set_current_dir(\"{DIR}\")\n    match r {\n        Ok(_) => {\n            println(\"changed\")\n            let _ = fs::write(\"made.txt\", \"hi\")\n        },\n        Err(e) => println(\"chdir failed: ${e}\"),\n    }\n    match fs::current_dir() {\n        Ok(d) => println(\"cwd=${d}\"),\n        Err(e) => println(\"err ${e}\"),\n    }\n}\n";

fn home() -> PathBuf {
    std::env::current_dir().expect("the test starts in a directory that exists")
}

#[test]
fn a_program_that_changes_directory_leaves_the_process_directory_alone() {
    let d = Scratch::new("vcwd");
    let _cwd = windjammer::test_utils::hold_cwd();
    let home = home();
    assert!(!home.join("made.txt").exists(), "a stale made.txt sits in the process directory");
    let mut out = String::new();
    let held = cwd_held_during(&home, || out = run_program(d.path(), CHDIR_PROGRAM));
    assert!(held, "the process working directory moved while an interpreted program ran");
    assert_eq!(std::env::current_dir().unwrap(), home);
    // the program's own view: its directory moved, relative writes landed there
    assert!(out.contains("changed"), "{out}");
    assert!(out.contains(&format!("cwd={}", d.path().display())), "{out}");
    assert_eq!(std::fs::read_to_string(d.join("made.txt")).unwrap(), "hi");
    assert!(!home.join("made.txt").exists(), "a relative write must not land in the process directory");
}

#[test]
fn a_program_without_chdir_sees_the_process_directory() {
    let d = Scratch::new("vcwd-plain");
    let _cwd = windjammer::test_utils::hold_cwd();
    let out = run_program(d.path(), "use std::fs\n\nfn main() {\n    match fs::current_dir() {\n        Ok(d) => println(\"cwd=${d}\"),\n        Err(e) => println(\"err ${e}\"),\n    }\n}\n");
    assert!(out.contains(&format!("cwd={}", home().display())), "{out}");
}

/// `test_utils::in_dir` (the per-thread directory override the check caches key on) never moves the process.
#[test]
fn in_dir_never_changes_the_process_working_directory() {
    let d = Scratch::new("vcwd-in-dir");
    let home = {
        let _cwd = windjammer::test_utils::hold_cwd();
        home()
    };
    let held = cwd_held_during(&home, || {
        windjammer::test_utils::in_dir(d.path(), || std::thread::sleep(std::time::Duration::from_millis(50)));
    });
    assert!(held, "in_dir moved the process working directory");
}

/// Mutation control: the sampler reports a process directory that differs from the one it is told to expect (what a
/// real chdir would look like), so the checks above cannot pass vacuously. (A real chdir here would be the very hazard
/// the isolation gate forbids.)
#[test]
fn the_sampler_notices_a_directory_that_differs() {
    let d = Scratch::new("vcwd-mutant");
    assert!(!cwd_held_during(d.path(), || std::thread::sleep(std::time::Duration::from_millis(20))), "the watcher must flag a cwd that is not the expected one");
}

/// The source scan: nothing under `src/interpreter` changes the host's working directory.
#[test]
fn the_interpreter_never_calls_the_hosts_chdir() {
    let needle = ["env::set_current_", "dir("].concat();
    let mut bad = Vec::new();
    let mut stack = vec![Path::new(env!("CARGO_MANIFEST_DIR")).join("src/interpreter")];
    while let Some(dir) = stack.pop() {
        for e in std::fs::read_dir(&dir).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().is_some_and(|x| x == "rs") {
                let text = std::fs::read_to_string(&p).unwrap();
                for (i, l) in text.lines().enumerate() {
                    if l.contains(&needle) && !l.trim_start().starts_with("//") {
                        bad.push(format!("{}:{}", p.display(), i + 1));
                    }
                }
            }
        }
    }
    assert!(bad.is_empty(), "interpreted programs keep a virtual working directory (virtual_cwd.rs): {bad:?}");
}

/// A relative `dir` of `process::run_in_dir` resolves against the program's directory after `fs::set_current_dir`
/// (the `virtual_cwd` row), and the process directory stays where it was.
#[test]
fn a_relative_run_in_dir_follows_the_programs_directory() {
    let d = Scratch::new("vcwd-run-in-dir");
    let _cwd = windjammer::test_utils::hold_cwd();
    std::fs::create_dir_all(d.join("sub")).unwrap();
    #[cfg(windows)]
    let (prog, args) = ("cmd", "[\"/c\", \"cd\"]");
    #[cfg(not(windows))]
    let (prog, args) = ("pwd", "[]");
    let src = format!(
        "use std::fs\nuse std::process\n\nfn main() {{\n    let _ = fs::set_current_dir(\"{{DIR}}\")\n    match process::run_in_dir(\"sub\", \"{prog}\", {args}) {{\n        Ok(o) => println(\"child=${{o}}\"),\n        Err(e) => println(\"err ${{e}}\"),\n    }}\n}}\n"
    );
    let home = home();
    let out = run_program(d.path(), &src);
    let printed = out.lines().find_map(|l| l.strip_prefix("child=")).unwrap_or_else(|| panic!("{out}"));
    assert_eq!(std::fs::canonicalize(printed.trim()).unwrap(), std::fs::canonicalize(d.join("sub")).unwrap(), "{out}");
    assert_eq!(std::env::current_dir().unwrap(), home);
}

/// `process::run_with_args` (and `process::run`) start the child in the program's directory after
/// `fs::set_current_dir`, like `run_in_dir` and `run_with_output`. The process directory holds no `marker.txt`, so a
/// child that started there cannot see it: this fails on every OS if the builtin ignores the program's directory.
#[test]
fn run_with_args_starts_in_the_programs_directory() {
    let d = Scratch::new("vcwd-run-args");
    let _cwd = windjammer::test_utils::hold_cwd();
    std::fs::write(d.join("marker.txt"), "x").unwrap();
    assert!(!home().join("marker.txt").exists(), "the process directory must not hold the marker");
    #[cfg(windows)]
    let (prog, args) = ("cmd", "[\"/c\", \"dir\", \"/b\"]");
    #[cfg(not(windows))]
    let (prog, args) = ("ls", "[]");
    let src = format!(
        "use std::fs\nuse std::process\n\nfn main() {{\n    let _ = fs::set_current_dir(\"{{DIR}}\")\n    match process::run_with_args(\"{prog}\", {args}) {{\n        Ok(o) => println(\"listing=${{o}}\"),\n        Err(e) => println(\"err ${{e}}\"),\n    }}\n}}\n"
    );
    let out = run_program(d.path(), &src);
    assert!(out.contains("marker.txt"), "the child did not start in the program's directory: {out}");
}

/// The path handed to a program's `{DIR}` literal has no backslash (an escape in a Windjammer string), so a Windows
/// temp path survives the round trip and the program's `fs::set_current_dir` succeeds.
#[test]
fn a_windows_style_path_is_spelled_without_backslashes_for_a_program() {
    assert_eq!(wj_path_literal(Path::new(r"C:\Users\x\Temp\wj-a")), "C:/Users/x/Temp/wj-a");
}
