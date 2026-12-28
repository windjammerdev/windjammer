#![cfg(feature = "jit")]

//! Machine code for functions that call each other (`resolved/jit/mod.rs::jit_group`). A caller is compiled together with
//! the functions it calls, and a callee outside the machine-code subset keeps the whole group in the closure engine. The
//! caller's own code used to stay behind in the module, calling a function that had none, so the next loop or function
//! that was compiled ended the run with `can't resolve symbol wj_<callee>`.

use std::process::{Command, Output};

const WJ: &str = env!("CARGO_BIN_EXE_wj");

fn run(program: &str, flags: &[&str], debug: bool) -> Output {
    let dir = tempfile::tempdir().expect("tempdir");
    let file = dir.path().join("main.wj");
    std::fs::write(&file, program).expect("write the program");
    let mut c = Command::new(WJ);
    // the run's own switches decide whether machine code runs, so the environment of the test run may not
    for v in ["WJ_JIT", "WJ_JIT_LOOP_HOT", "WJ_JIT_DEBUG"] {
        c.env_remove(v);
    }
    if debug {
        c.env("WJ_JIT_DEBUG", "1");
    }
    c.args(["run", "--interpret", "--no-lint"])
        .args(flags)
        .arg(&file)
        .current_dir(dir.path())
        .output()
        .expect("wj run")
}

/// Counter `name` of a `WJ_JIT_DEBUG` run's `[fast]` line.
fn counter(err: &str, name: &str) -> u64 {
    let line = err.lines().find_map(|l| l.strip_prefix("[fast] ")).expect("no [fast] line");
    let mut words = line.split_whitespace();
    while let Some(w) = words.next() {
        if w == name {
            return words.next().and_then(|n| n.parse().ok()).expect("counter value");
        }
    }
    panic!("no {name} counter in `{line}`")
}

/// The `while` loop of `main` was compiled to machine code (so the module was still usable when it was reached).
fn main_loop_compiled(program: &str, err: &str) -> bool {
    let line = program.lines().position(|l| l.contains("while k < 100000")).expect("main's loop") + 1;
    err.lines().any(|l| l.starts_with("[jit] loop ") && l.trim_end().ends_with(&format!(":{line}: compiled")))
}

/// The debug run of `program`: it succeeds, and its stderr is the `[jit]`, `[fast]` and other debug lines.
fn debug_run(program: &str) -> String {
    let out = run(program, &[], true);
    assert!(out.status.success(), "{}\n{}", out.status, String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stderr).into_owned()
}

/// The program prints `expected` with machine code and without it, and says nothing else.
fn same_with_and_without_machine_code(program: &str, expected: &str) {
    for flags in [&["--no-jit"][..], &[][..]] {
        let out = run(program, flags, false);
        let (stdout, stderr) = (
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr),
        );
        assert!(
            out.status.success(),
            "{flags:?}: {}\n{stderr}\n--- program ---\n{program}",
            out.status
        );
        assert_eq!(
            (stdout.as_ref(), stderr.as_ref()),
            (expected, ""),
            "{flags:?}\n--- program ---\n{program}"
        );
    }
}

/// `helpers`, called often enough to be compiled, then a loop that is compiled after them.
fn program(helpers: &str, call: &str) -> String {
    format!(
        r#"{helpers}
fn main() {{
    let mut lines: Vec<string> = []
    for i in 0..500 {{
        lines.push("${{{call}}}")
    }}
    println(lines[3])
    println(lines[499])
    let mut sum = 0
    let mut k = 0
    while k < 100000 {{
        sum = sum + k * k % 11
        k = k + 1
    }}
    println(sum)
}}
"#
    )
}

/// A `for` keeps `floor_div` out of the machine-code subset; `floor_mod` alone is in it.
const FLOOR_DIV: &str = r#"
fn floor_div(a: int, b: int) -> int {
    let mut q = a / b
    for _ in 0..1 {
        if a % b < 0 {
            q = q - 1
        }
    }
    q
}
"#;

#[test]
fn a_callee_without_machine_code_leaves_the_caller_in_the_closures() {
    let helpers = format!(
        "{FLOOR_DIV}\nfn floor_mod(a: int, b: int) -> int {{\n    a - floor_div(a, b) * b\n}}\n"
    );
    let p = program(&helpers, "floor_mod(i - 200, 7)");
    same_with_and_without_machine_code(&p, "6\n5\n400003\n");
    let err = debug_run(&p);
    assert!(main_loop_compiled(&p, &err), "main's loop did not run as machine code:\n{err}");
}

#[test]
fn a_loop_in_the_caller_and_a_callee_two_calls_away() {
    let helpers = format!(
        r#"{FLOOR_DIV}
fn floor_mod(a: int, b: int) -> int {{
    a - floor_div(a, b) * b
}}

fn row(n: int) -> int {{
    let mut total = 0
    let mut i = 0
    while i < 9 {{
        total = total + floor_mod(n - i, 7)
        i = i + 1
    }}
    total
}}
"#
    );
    let p = program(&helpers, "row(i - 200)");
    same_with_and_without_machine_code(&p, "32\n30\n400003\n");
    let err = debug_run(&p);
    assert!(main_loop_compiled(&p, &err), "main's loop did not run as machine code:\n{err}");
}

/// The callee is compiled first, on its own; a later group finds it in the module and calls it where it is.
///
/// Calls are counted in `try_jit` and a function is compiled on its 65th (`HOT` = 64). Each `stepped` call makes one
/// `twice` call, then one `both` call, which makes two more `twice` calls: `twice` reaches its 65th call in the 22nd
/// `stepped` call and is compiled alone (it calls nothing). `both` and `stepped` reach theirs in the 65th. The `for`
/// keeps `stepped` out of the machine-code subset, so its group, if it is tried first, defines nothing. `both`'s group
/// is `both` and `twice`, and the reuse filter skips `twice`: `jitreuse` counts it.
#[test]
fn a_callee_that_already_has_machine_code_is_used_again() {
    let helpers = r#"
fn twice(n: int) -> int {
    n + n
}

fn both(n: int) -> int {
    twice(n) + twice(n + 1)
}

fn stepped(n: int) -> int {
    let mut r = twice(n)
    for _ in 0..1 {
        r = r + 1
    }
    r + both(n)
}
"#;
    let p = program(helpers, "stepped(i)");
    same_with_and_without_machine_code(&p, "21\n2997\n400003\n");
    let err = debug_run(&p);
    // without the reuse filter `twice` is defined a second time, which turns machine code off for the run: nothing is
    // reused and main's loop is not compiled (`twice`'s own calls already ran as machine code, so `jitcalls` is not 0)
    assert!(counter(&err, "jitreuse") > 0, "no group reused a function an earlier group compiled:\n{err}");
    assert!(counter(&err, "jitcalls") > 0, "no call ran as machine code:\n{err}");
    assert!(main_loop_compiled(&p, &err), "main's loop did not run as machine code:\n{err}");
}
