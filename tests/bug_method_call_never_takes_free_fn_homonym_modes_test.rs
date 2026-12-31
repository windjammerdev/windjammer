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

//! A method call never takes the parameter modes of a free function that shares its name.
//!
//! `a.wj` declares `Holder::fail(self, code, msg: string)` and calls `self.fail(3, "negative")`;
//! `b.wj` declares a private free `fail(what: string, n)` and calls it with bare bindings. The
//! bare-pass hint pass looked the plain call `fail(what, n)` up by every key ending in `::fail`,
//! so it reached `Holder::fail` too and applied argument `n` to the method's formal `msg`
//! (a method's argument `i` is its formal `i + 1`). `msg` became Borrowed at the method's call
//! sites while the method still declared `msg: String`, and rustc refused `self.fail(3_u32,
//! "negative")` with E0308. A plain call names a free function by its declaration, never a
//! method, so neither file's functions change the other's.

use std::fs;
use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

const WJ: &str = env!("CARGO_BIN_EXE_wj");

fn write_files(dir: &Path, files: &[(&str, &str)]) {
    fs::create_dir_all(dir).unwrap();
    for (name, body) in files {
        fs::write(dir.join(name), body).unwrap();
    }
}

fn interpreted(dir: &Path) -> String {
    let o = Command::new(WJ)
        .args(["run", "--interpret", "--no-lint"])
        .arg(dir.join("main.wj"))
        .output()
        .expect("wj run --interpret");
    assert!(
        o.status.success(),
        "interpreter failed:\n{}",
        String::from_utf8_lossy(&o.stderr)
    );
    String::from_utf8_lossy(&o.stdout).to_string()
}

/// Build `dir` to Rust, compile `main.rs` with rustc (it declares its own modules), run it, and
/// return its stdout.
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
    assert!(
        b.status.success(),
        "wj build failed:\n{}",
        String::from_utf8_lossy(&b.stderr)
    );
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
        "generated Rust does not compile:\n{}\n--- a.rs ---\n{}",
        String::from_utf8_lossy(&c.stderr),
        fs::read_to_string(out.join("a.rs")).unwrap_or_default()
    );
    let r = Command::new(&bin).output().unwrap();
    assert!(r.status.success());
    String::from_utf8_lossy(&r.stdout).to_string()
}

fn assert_both_engines(files: &[(&str, &str)], want: &str) {
    let tmp = TempDir::new().unwrap();
    write_files(tmp.path(), files);
    assert_eq!(interpreted(tmp.path()), want, "interpreter output");
    assert_eq!(compiled(tmp.path()), want, "compiled output");
}

const MAIN: &str = r#"mod a
mod b
use a::Holder
fn main() {
    let mut h = Holder { failed: false, err: a::make_fault(0, "") }
    let ok = h.check(-1)
    println("${ok} ${h.err.code} ${h.err.msg}")
    b::report("bad", 7)
}
"#;

#[test]
fn method_text_formal_keeps_its_mode_beside_free_fn_homonym() {
    let a = r#"pub struct Fault { pub code: u32, pub msg: string }
pub fn make_fault(code: u32, msg: string) -> Fault { Fault { code: code, msg: msg } }
pub struct Holder { pub failed: bool, pub err: Fault }
impl Holder {
    pub fn fail(self, code: u32, msg: string) {
        if !self.failed { self.failed = true; self.err = make_fault(code, msg) }
    }
    pub fn check(self, v: i64) -> bool {
        if v < 0 { self.fail(3, "negative"); return false }
        true
    }
}
"#;
    let b = r#"fn fail(what: string, n: usize) { println("${what} ${n}") }
pub fn report(what: string, n: usize) { fail(what, n) }
"#;
    assert_both_engines(
        &[("main.wj", MAIN), ("a.wj", a), ("b.wj", b)],
        "false 3 negative\nbad 7\n",
    );
}

#[test]
fn method_u8_formal_keeps_its_width_beside_free_fn_i64_homonym() {
    let a = r#"pub struct Fault { pub code: u8, pub msg: string }
pub fn make_fault(code: u8, msg: string) -> Fault { Fault { code: code, msg: msg } }
pub struct Holder { pub failed: bool, pub err: Fault }
impl Holder {
    pub fn fail(self, code: u8, msg: string) {
        if !self.failed { self.failed = true; self.err = make_fault(code, msg) }
    }
    pub fn check(self, v: i64) -> bool {
        if v < 0 { self.fail(200, "negative"); return false }
        true
    }
}
"#;
    let b = r#"fn fail(what: string, n: i64) { println("${what} ${n}") }
pub fn report(what: string, n: i64) { fail(what, n) }
"#;
    let main = MAIN.replace("b::report(\"bad\", 7)", "b::report(\"bad\", 5000000000)");
    assert_both_engines(
        &[("main.wj", &main), ("a.wj", a), ("b.wj", b)],
        "false 200 negative\nbad 5000000000\n",
    );
}
