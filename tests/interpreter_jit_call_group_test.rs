#![cfg(feature = "jit")]

//! Machine code for functions that call each other (`resolved/jit/mod.rs::jit_group`). A caller is compiled together with
//! the functions it calls, and a callee outside the machine-code subset keeps the whole group in the closure engine. The
//! caller's own code used to stay behind in the module, calling a function that had none, so the next loop or function
//! that was compiled ended the run with `can't resolve symbol wj_<callee>`.

use std::process::{Command, Output};

const WJ: &str = env!("CARGO_BIN_EXE_wj");

fn run(program: &str, flags: &[&str]) -> Output {
    let dir = tempfile::tempdir().expect("tempdir");
    let file = dir.path().join("main.wj");
    std::fs::write(&file, program).expect("write the program");
    Command::new(WJ)
        .args(["run", "--interpret", "--no-lint"])
        .args(flags)
        .arg(&file)
        .current_dir(dir.path())
        .output()
        .expect("wj run")
}

/// The program prints `expected` with machine code and without it, and says nothing else.
fn same_with_and_without_machine_code(program: &str, expected: &str) {
    for flags in [&["--no-jit"][..], &[][..]] {
        let out = run(program, flags);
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
    same_with_and_without_machine_code(
        &program(&helpers, "floor_mod(i - 200, 7)"),
        "6\n5\n400003\n",
    );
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
    same_with_and_without_machine_code(&program(&helpers, "row(i - 200)"), "32\n30\n400003\n");
}

/// The callee is compiled first, for its own calls; the caller's group then finds it in the module.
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
    if n < 250 {
        return twice(n)
    }
    both(n)
}
"#;
    same_with_and_without_machine_code(&program(helpers, "stepped(i)"), "6\n1998\n400003\n");
}
