#![cfg(any(
    not(any(
        feature = "parser_tests",
        feature = "analyzer_tests",
        feature = "codegen_tests",
        feature = "interpreter_tests",
        feature = "conformance_tests",
        feature = "integration_tests",
    )),
    feature = "integration_tests",
))]

//! A discarded expression statement in the middle of a body is not the function's implicit return.
//! Only the last statement of the body is, decided from the body's structure: an `if`/`match` in tail
//! position hands that role to the last statement of each branch; a loop body and every earlier
//! statement are discarded. Integer width inference once constrained every expression statement to the
//! return type, so `self.entities.pop()` (an `i64?`) before the tail of a `-> Vec<u8>?` method was
//! refused with WJ0027 "must be U8 (implicit return) but was I64".
//!
//! Valid programs run through `wj check`, the interpreter and the compiled build, and both engines
//! print the same output. The must-fail cases keep real tail-return conflicts refused.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};
use tempfile::TempDir;

const WJ: &str = env!("CARGO_BIN_EXE_wj");

fn write_program(dir: &Path, src: &str) {
    fs::create_dir_all(dir).unwrap();
    fs::write(dir.join("main.wj"), src).unwrap();
}

fn text(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

fn check(dir: &Path) -> Output {
    Command::new(WJ)
        .arg("check")
        .arg(dir)
        .output()
        .expect("wj check")
}

fn check_clean(dir: &Path) {
    let o = check(dir);
    let t = text(&o);
    assert!(
        o.status.success() && !t.contains("WJ0027"),
        "wj check must accept the program:\n{t}"
    );
}

fn check_refuses(dir: &Path, want: &str) {
    let o = check(dir);
    let t = text(&o);
    assert!(
        !o.status.success(),
        "wj check must refuse the program:\n{t}"
    );
    assert!(
        t.contains("WJ0027") && t.contains(want),
        "expected WJ0027 `{want}`:\n{t}"
    );
}

fn interpreted(dir: &Path) -> String {
    let o = Command::new(WJ)
        .args(["run", "--interpret", "--no-lint"])
        .arg(dir.join("main.wj"))
        .output()
        .expect("wj run --interpret");
    assert!(o.status.success(), "interpreter failed:\n{}", text(&o));
    String::from_utf8_lossy(&o.stdout).to_string()
}

fn compiled(dir: &Path) -> String {
    let tmp = TempDir::new().unwrap();
    let out = tmp.path().join("out");
    let b = Command::new(WJ)
        .arg("build")
        .arg(dir)
        .arg("-o")
        .arg(&out)
        .args(["--no-cargo", "--no-lint"])
        .output()
        .expect("wj build");
    assert!(b.status.success(), "wj build failed:\n{}", text(&b));
    let bin = tmp.path().join("prog");
    let c = Command::new("rustc")
        .arg(out.join("main.rs"))
        .arg("-o")
        .arg(&bin)
        .args(["--edition", "2021", "-A", "warnings"])
        .output()
        .expect("rustc");
    assert!(
        c.status.success(),
        "generated Rust does not compile:\n{}",
        text(&c)
    );
    let r = Command::new(&bin).output().unwrap();
    assert!(r.status.success());
    String::from_utf8_lossy(&r.stdout).to_string()
}

/// Check accepts it; interpreter and compiled build print `want`.
fn assert_valid_with_parity(src: &str, want: &[&str]) {
    let tmp = TempDir::new().unwrap();
    write_program(tmp.path(), src);
    check_clean(tmp.path());
    let interp = interpreted(tmp.path());
    let lines: Vec<&str> = interp.lines().map(str::trim).collect();
    assert_eq!(lines, want, "interpreter output");
    assert_eq!(
        compiled(tmp.path()),
        interp,
        "compiled output differs from the interpreter"
    );
}

/// Mutant: constrain every expression statement to the return type (`return_type` in place of
/// `implicit_return` in the `Statement::Expression` arm) -> WJ0027 on `self.entities.pop()`.
#[test]
fn midbody_pop_is_not_the_implicit_return() {
    assert_valid_with_parity(
        r#"
pub struct Store { dense: Vec<u8>, entities: Vec<i64>, }
impl Store {
    pub fn remove(self) -> Vec<u8>? {
        self.dense.pop()
        self.entities.pop()
        Some(Vec::new())
    }
}

fn main() {
    let mut s = Store { dense: [1, 2], entities: [3, 4] }
    println("${s.remove().is_some()}")
}
"#,
        &["true"],
    );
}

/// Mutant: pass `ReturnPosition::Tail` to the branches of every `if` (not the `if`'s own position)
/// -> WJ0027 on the non-tail `if` branch `self.entities.pop()`. The `else` is `Some(0)`, not `None`:
/// the Rust backend emits a discarded bare `None;`, which rustc refuses (E0282), a separate defect.
#[test]
fn midbody_if_branch_is_not_the_implicit_return() {
    assert_valid_with_parity(
        r#"
pub struct Store { entities: Vec<i64>, }
impl Store {
    pub fn drain_one(self, c: bool) -> Vec<u8>? {
        if c { self.entities.pop() } else { Some(0) }
        Some(Vec::new())
    }
}

fn main() {
    let mut s = Store { entities: [3, 4] }
    println("${s.drain_one(true).is_some()}")
    println("${s.entities.len()}")
}
"#,
        &["true", "1"],
    );
}

/// Mutant: pass `ReturnPosition::Tail` to a `while` body -> WJ0027 on the body's last statement.
#[test]
fn loop_body_tail_is_not_the_implicit_return() {
    assert_valid_with_parity(
        r#"
pub struct Store { entities: Vec<i64>, }
impl Store {
    pub fn clear(self) -> Vec<u8>? {
        while self.entities.len() > 0 {
            self.entities.pop()
        }
        Some(Vec::new())
    }
}

fn main() {
    let mut s = Store { entities: [3, 4] }
    println("${s.clear().is_some()}")
    println("${s.entities.len()}")
}
"#,
        &["true", "0"],
    );
}

/// Mutant: constrain every `match` arm to the return type (`return_type` in place of
/// `implicit_return` in the `Statement::Match` arm) -> WJ0027 "match arm return".
/// Check and interpreter only: the Rust backend does not yet compile a value `match` in statement
/// position (it emits no `;` after the `match`, so rustc refuses it with E0308), a separate defect.
#[test]
fn midbody_match_arm_is_not_the_implicit_return() {
    let tmp = TempDir::new().unwrap();
    write_program(
        tmp.path(),
        r#"
pub struct Store { entities: Vec<i64>, }
impl Store {
    pub fn drain_one(self, c: bool) -> Vec<u8>? {
        match c { true => self.entities.pop(), false => None }
        Some(Vec::new())
    }
}

fn main() {
    let mut s = Store { entities: [3, 4] }
    println("${s.drain_one(true).is_some()}")
    println("${s.entities.len()}")
}
"#,
    );
    check_clean(tmp.path());
    let lines: Vec<String> = interpreted(tmp.path())
        .lines()
        .map(|l| l.trim().to_string())
        .collect();
    assert_eq!(lines, ["true", "1"]);
}

/// Must still fail. Mutant: pass `ReturnPosition::Discarded` to the branches of every `if` -> the
/// tail `if` is no longer checked against `-> u8` and the conflict is lost.
#[test]
fn tail_if_branch_conflict_is_still_refused() {
    let tmp = TempDir::new().unwrap();
    write_program(
        tmp.path(),
        r#"
fn pick(x: i64, c: bool) -> u8 {
    if c { x } else { 0 }
}

fn main() {
    println("${pick(3, true)}")
}
"#,
    );
    check_refuses(tmp.path(), "must be U8 (implicit return) but was I64");
}

/// Must still fail: the tail `if` returns `self.entities.pop()` (an `i64?`) from a `-> Vec<u8>?`
/// method. Same mutant as above.
#[test]
fn tail_if_pop_conflict_is_still_refused() {
    let tmp = TempDir::new().unwrap();
    write_program(
        tmp.path(),
        r#"
pub struct Store { entities: Vec<i64>, }
impl Store {
    pub fn remove(self, c: bool) -> Vec<u8>? {
        if c { self.entities.pop() } else { None }
    }
}

fn main() {
    let mut s = Store { entities: [3] }
    println("${s.remove(true).is_some()}")
}
"#,
    );
    check_refuses(tmp.path(), "must be U8 (implicit return) but was I64");
}

/// Must still fail. Mutant: the `Statement::Match` arm never constrains (`None` in place of
/// `implicit_return`) -> the tail `match` arm conflict is lost.
#[test]
fn tail_match_arm_conflict_is_still_refused() {
    let tmp = TempDir::new().unwrap();
    write_program(
        tmp.path(),
        r#"
pub struct Store { entities: Vec<i64>, }
impl Store {
    pub fn remove(self, c: bool) -> Vec<u8>? {
        match c { true => self.entities.pop(), false => None }
    }
}

fn main() {
    let mut s = Store { entities: [3] }
    println("${s.remove(true).is_some()}")
}
"#,
    );
    check_refuses(tmp.path(), "must be U8 (match arm return) but was I64");
}

/// Must still fail: a function tail `self.entities.pop()` (an `i64?`) under `-> Vec<u8>?`. Integer
/// width inference does not refuse this one (the return width lands on the tail first, and widening
/// `u8` to `i64` is a safe cast), so the pin is that some gate refuses it: `wj check`, or rustc on
/// the emitted Rust. Mutant: none in this change; it guards against a future change that lets the
/// program through every gate.
#[test]
fn function_tail_pop_conflict_is_still_refused() {
    let tmp = TempDir::new().unwrap();
    write_program(
        tmp.path(),
        r#"
pub struct Store { dense: Vec<u8>, entities: Vec<i64>, }
impl Store {
    pub fn remove(self) -> Vec<u8>? {
        self.dense.pop()
        self.entities.pop()
    }
}

fn main() {
    let mut s = Store { dense: [1], entities: [3] }
    println("${s.remove().is_some()}")
}
"#,
    );
    let c = check(tmp.path());
    if !c.status.success() {
        return;
    }
    let out = tmp.path().join("out");
    let b = Command::new(WJ)
        .arg("build")
        .arg(tmp.path())
        .arg("-o")
        .arg(&out)
        .args(["--no-cargo", "--no-lint"])
        .output()
        .expect("wj build");
    if !b.status.success() {
        return;
    }
    let r = Command::new("rustc")
        .arg(out.join("main.rs"))
        .arg("-o")
        .arg(tmp.path().join("prog"))
        .args(["--edition", "2021", "-A", "warnings"])
        .output()
        .expect("rustc");
    assert!(
        !r.status.success(),
        "a tail `i64?` under `-> Vec<u8>?` passed wj check and rustc:\n{}",
        text(&c)
    );
    assert!(text(&r).contains("E0308"), "{}", text(&r));
}

/// Must still fail: the tail `match` arm is a `{ ... }` block whose own tail is a `match` returning
/// `self.entities.pop()` (an `i64?`) from a `-> Vec<u8>?` method. The arm block inherits the tail
/// position, through the nesting. Mutant: the `Statement::Match` arm body walked as a value block
/// (always `Discarded`) -> the inner `match` never sees the return type and the conflict is lost.
#[test]
fn tail_match_arm_block_inner_match_conflict_is_still_refused() {
    let tmp = TempDir::new().unwrap();
    write_program(
        tmp.path(),
        r#"
pub struct Store { entities: Vec<i64>, }
impl Store {
    pub fn remove(self, c: bool, d: bool) -> Vec<u8>? {
        match c {
            true => {
                match d { true => self.entities.pop(), false => None }
            }
            false => None
        }
    }
}

fn main() {
    let mut s = Store { entities: [3] }
    println("${s.remove(true, true).is_some()}")
}
"#,
    );
    check_refuses(tmp.path(), "must be U8 (match arm return) but was I64");
}

/// Must still fail: as above with an `if` as the arm block's tail. Same mutant: the inner `if`'s
/// branches are never checked against `-> Vec<u8>?`.
#[test]
fn tail_match_arm_block_inner_if_conflict_is_still_refused() {
    let tmp = TempDir::new().unwrap();
    write_program(
        tmp.path(),
        r#"
pub struct Store { entities: Vec<i64>, }
impl Store {
    pub fn remove(self, c: bool, d: bool) -> Vec<u8>? {
        match c {
            true => {
                if d { self.entities.pop() } else { None }
            }
            false => None
        }
    }
}

fn main() {
    let mut s = Store { entities: [3] }
    println("${s.remove(true, true).is_some()}")
}
"#,
    );
    check_refuses(tmp.path(), "must be U8 (implicit return) but was I64");
}

/// Must still fail: the function's tail is a `{ ... }` block statement whose tail `match` returns an
/// `i64` from a `-> u8` function. Mutant: a tail expression-statement block walked as a value block
/// (always `Discarded`) -> the inner `match` arms are never checked against `-> u8`.
#[test]
fn tail_block_statement_inner_match_conflict_is_still_refused() {
    let tmp = TempDir::new().unwrap();
    write_program(
        tmp.path(),
        r#"
fn pick(c: bool, x: i64) -> u8 {
    {
        match c { true => x, false => 0 }
    }
}

fn main() {
    println("${pick(true, 3)}")
}
"#,
    );
    check_refuses(tmp.path(), "must be U8 (match arm return) but was I64");
}
