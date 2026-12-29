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

//! Two literal-text shapes that printed the wrong Rust type:
//!
//! - a literal a closure gives to a free function that declares `fn(..) -> string` is the owned text the declaration
//!   names (`apply(|_| "four")`), not a `&str` (E0308);
//! - the empty-literal default of an `Option<&str>` (`s.split(" ").next().unwrap_or("")`) stays the bare `""`, as any
//!   other literal does, not `String::new()` (E0308).
//!
//! Each program compiles with rustc and prints what the interpreter prints.

#[path = "common/test_utils.rs"]
mod test_utils;

use std::path::Path;
use std::process::Command;

const CASES: &[(&str, &str, &str)] = &[
    (
        "closure literal given to a free function",
        r#"fn apply(f: fn(int) -> string) -> string {
    f(4)
}
fn main() {
    let r = apply(|_| "four")
    println("${r}")
}
"#,
        "four",
    ),
    (
        "closure literal given to a free function with a leading argument",
        r#"fn apply_to(n: int, f: fn(int) -> string) -> string {
    f(n)
}
fn main() {
    let r = apply_to(7, |_| "seven")
    println("${r}")
}
"#,
        "seven",
    ),
    (
        "empty literal default of split().next()",
        r#"fn main() {
    let s = "hello world"
    let first = s.split(" ").next().unwrap_or("")
    println("[${first}]")
}
"#,
        "[hello]",
    ),
    (
        "empty literal default of lines().next() on empty text",
        r#"fn main() {
    let s = ""
    let line = s.lines().next().unwrap_or("")
    println("[${line}]")
}
"#,
        "[]",
    ),
];

fn run(cmd: &mut Command) -> (bool, String) {
    let out = cmd.output().expect("spawn");
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr),
    )
}

fn interpreted(dir: &Path) -> String {
    let (ok, out) = run(Command::new(test_utils::wj_binary())
        .args(["run", "--interpret", "main.wj"])
        .current_dir(dir));
    assert!(ok, "interpreter failed:\n{out}");
    out.trim().to_string()
}

fn compiled(dir: &Path) -> Result<String, String> {
    let out_dir = dir.join("out");
    let (ok, out) = run(Command::new(test_utils::wj_binary())
        .args(["build", "main.wj", "-o", "out", "--no-cargo"])
        .current_dir(dir));
    if !ok {
        return Err(format!("wj build failed:\n{out}"));
    }
    let rs = std::fs::read_to_string(out_dir.join("main.rs")).expect("generated main.rs");
    let (ok, diag) = run(Command::new("rustc")
        .args(["--edition", "2021", "-A", "warnings", "-o"])
        .arg(dir.join("prog"))
        .arg(out_dir.join("main.rs")));
    if !ok {
        return Err(format!("rustc rejected the generated Rust:\n{diag}\n{rs}"));
    }
    let (ok, stdout) = run(&mut Command::new(dir.join("prog")));
    if !ok {
        return Err(format!("compiled program failed:\n{stdout}\n{rs}"));
    }
    Ok(stdout.trim().to_string())
}

#[test]
fn literal_text_shapes_compile_and_match_the_interpreter() {
    let mut failures = Vec::new();
    for (name, src, want) in CASES {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("main.wj"), src).unwrap();
        let interp = interpreted(dir.path());
        if interp != *want {
            failures.push(format!(
                "[{name}] interpreter gave {interp:?}, want {want:?}"
            ));
            continue;
        }
        match compiled(dir.path()) {
            Ok(got) if got == interp => {}
            Ok(got) => failures.push(format!("[{name}] compiled {got:?}, interpreter {interp:?}")),
            Err(e) => failures.push(format!("[{name}] {e}")),
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}
