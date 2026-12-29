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

//! A binary operand keeps the width it declares. `half: int` is `i64`, so in `(i / half) % 2 == 0` neither
//! operand is cast to `i32`, and a cast the generator does place wraps its whole operand in parentheses.
//! Each program runs on both engines: the interpreter's output is the expected value, and the compiled Rust
//! (built by `wj build`, then rustc) must compile and print the same.

#[path = "common/test_utils.rs"]
mod test_utils;

use std::path::Path;
use std::process::Command;

const CASES: &[(&str, &str, &str)] = &[
    (
        "(i / half) % 2 == 0 with a range counter and an int parameter",
        "24",
        r#"fn f(half: int) -> int {
    let mut n: int = 0
    for i in 0..48 { if (i / half) % 2 == 0 { n += 1 } }
    n
}
fn main() { println("${f(12)}") }
"#,
    ),
    (
        "(a - b) % m with int parameters and a range counter",
        "10",
        r#"fn f(a: int, b: int, m: int) -> int {
    let mut n: int = 0
    for i in 0..48 { if (a - b + i) % m == 0 { n += 1 } }
    n
}
fn main() { println("${f(12, 2, 5)}") }
"#,
    ),
    (
        "(i / k) as usize indexes a vector",
        "78",
        r#"fn f(k: int) -> int {
    let v = vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12]
    let mut n: int = 0
    for i in 0..12 {
        let j = (i / k) as usize
        n += v[j]
    }
    n
}
fn main() { println("${f(1)}") }
"#,
    ),
    (
        "(i / k) % 2 over a usize range with a usize parameter",
        "24",
        r#"fn f(n: usize, k: usize) -> int {
    let mut c: int = 0
    for i in 0..n { if (i / k) % 2 == 0 { c += 1 } }
    c
}
fn main() { println("${f(48, 12)}") }
"#,
    ),
    (
        "(i / half) in a let with an int parameter",
        "24",
        r#"fn f(half: int) -> int {
    let mut n: int = 0
    for i in 0..48 {
        let q = (i / half) % 2
        if q == 0 { n += 1 }
    }
    n
}
fn main() { println("${f(12)}") }
"#,
    ),
    (
        "widening an i32 parameter at a return, an early return and an if branch keeps its casts",
        "5 6 7",
        r#"fn widen(k: i32) -> int { k }
fn early(k: i32, big: bool) -> int {
    if big { return k }
    0
}
fn pick(k: i32, flag: bool) -> int {
    if flag { k } else { 0 }
}
fn main() { println("${widen(5)} ${early(6, true)} ${pick(7, true)}") }
"#,
    ),
    (
        "an if-let payload that shadows an int parameter keeps its own width",
        "7",
        r#"fn f(n: int, o: Option<i32>) -> int {
    if let Some(n) = o { return n }
    n
}
fn main() { println("${f(1, Some(7))}") }
"#,
    ),
    (
        "a struct field divisor",
        "24",
        r#"struct S { half: int }
fn f(s: S) -> int {
    let mut n: int = 0
    for i in 0..48 { if (i / s.half) % 2 == 0 { n += 1 } }
    n
}
fn main() { println("${f(S { half: 12 })}") }
"#,
    ),
    (
        "a call divisor",
        "24",
        r#"fn h() -> int { 12 }
fn f() -> int {
    let mut n: int = 0
    for i in 0..48 { if (i / h()) % 2 == 0 { n += 1 } }
    n
}
fn main() { println("${f()}") }
"#,
    ),
];

/// `name as ty` with `name` a whole identifier (`hi as i64` is not `i as i64`).
fn has_word_cast(rs: &str, name: &str, ty: &str) -> bool {
    let pat = format!("{name} as {ty}");
    rs.match_indices(&pat).any(|(at, _)| !rs[..at].chars().next_back().is_some_and(|c| c.is_alphanumeric() || c == '_'))
}

fn run(cmd: &mut Command) -> (bool, String) {
    let out = cmd.output().expect("spawn");
    (out.status.success(), String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr))
}

fn interpreted(dir: &Path) -> String {
    let (ok, out) = run(Command::new(test_utils::wj_binary()).args(["run", "--interpret", "main.wj"]).current_dir(dir));
    assert!(ok, "interpreter failed:\n{out}");
    out.lines().find(|l| !l.trim().is_empty() && l.trim().chars().all(|c| c.is_ascii_digit() || c == ' ')).unwrap_or("").trim().to_string()
}

fn compiled(dir: &Path) -> Result<(String, String), String> {
    let out_dir = dir.join("out");
    let _ = std::fs::remove_dir_all(&out_dir);
    let (ok, out) = run(Command::new(test_utils::wj_binary()).args(["build", "main.wj", "-o", "out", "--no-cargo"]).current_dir(dir));
    if !ok {
        return Err(format!("wj build failed:\n{out}"));
    }
    let rs = std::fs::read_to_string(out_dir.join("main.rs")).expect("generated main.rs");
    let (ok, diag) = run(Command::new("rustc").args(["--edition", "2021", "-A", "warnings", "-o"]).arg(dir.join("prog")).arg(out_dir.join("main.rs")));
    if !ok {
        return Err(format!("rustc rejected the generated Rust:\n{diag}\n{rs}"));
    }
    let (ok, stdout) = run(&mut Command::new(dir.join("prog")));
    assert!(ok, "{stdout}");
    Ok((stdout.trim().to_string(), rs))
}

#[test]
fn division_and_modulo_operands_keep_declared_width_on_both_engines() {
    let mut failures = Vec::new();
    for (name, want, src) in CASES {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("main.wj"), src).unwrap();
        let interp = interpreted(dir.path());
        if interp != *want {
            failures.push(format!("[{name}] interpreter printed {interp:?}, expected {want:?}"));
            continue;
        }
        match compiled(dir.path()) {
            Ok((got, rs)) => {
                if got != *want {
                    failures.push(format!("[{name}] compiled printed {got:?}, expected {want:?}\n{rs}"));
                }
                // a width the program declares (`int` is i64) is never narrowed at an operand
                if rs.contains(" as i32") {
                    failures.push(format!("[{name}] an operand was narrowed to i32:\n{rs}"));
                }
                // a counter the solver gave `i64` is not converted to `i64` again
                if has_word_cast(&rs, "i", "i64") {
                    failures.push(format!("[{name}] the i64 counter was cast to i64:\n{rs}"));
                }
            }
            Err(e) => failures.push(format!("[{name}] {e}")),
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n---\n"));
}
