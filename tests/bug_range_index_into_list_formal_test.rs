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

//! A range index passed to a formal declared `Vec<T>` (`count(bytes[0..2])` with `count(bytes: Vec<u8>)`).
//!
//! The range lowers to a Rust slice. A formal declared `Vec<T>` is emitted as `Vec<T>` or `&Vec<T>`, so the
//! argument is copied into a list (`bytes[0..2].to_vec()`, borrowed when the emitted formal is a reference) instead
//! of passing `&bytes[0..2]` (rustc E0308, expected `&Vec<u8>`, found `&[u8]`). A formal declared `&[T]` or
//! `&Vec<T>` is emitted as `&[T]` and keeps the plain borrow of the range.

use std::fs;
use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

const WJ: &str = env!("CARGO_BIN_EXE_wj");

/// Callees with list, slice and text formals, each given a range index.
const PROGRAM: &str = r#"
fn count(bytes: Vec<u8>) -> int { bytes.len() as int }

fn keep(bytes: Vec<u8>) -> Vec<u8> {
    let mut out = bytes
    out.push(9 as u8)
    out
}

fn view(bytes: &[u8]) -> int { bytes.len() as int }

fn view_vec(bytes: &Vec<u8>) -> int { bytes.len() as int }

fn label(s: string) -> string { s + "!" }

struct Acc {
    total: int,
}

impl Acc {
    fn add(self, xs: Vec<u8>) -> int { self.total + xs.len() as int }
}

fn head_count(bytes: Vec<u8>) -> int {
    count(bytes[0..2])
}

fn main() {
    let bytes: Vec<u8> = [1 as u8, 2 as u8, 3 as u8, 4 as u8]
    let a = Acc { total: 10 }
    let text = "hello"
    println("${count(bytes[0..2])} ${keep(bytes[1..3]).len()} ${a.add(bytes[0..4])} ${head_count(bytes)}")
    println("${view(bytes[0..3])} ${view_vec(bytes[0..1])} ${label(text[0..2])} ${bytes.len()}")
}
"#;

fn write_program(dir: &Path) {
    fs::write(dir.join("main.wj"), PROGRAM).unwrap();
}

/// The generated `main.rs` for `PROGRAM`.
fn generated_rust(dir: &Path) -> String {
    let out = dir.join("out");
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
    fs::read_to_string(out.join("main.rs")).expect("main.rs")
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

/// Compile the generated Rust with rustc, run it, and return its stdout.
fn compiled(dir: &Path) -> String {
    let main_rs = generated_rust(dir);
    let src = dir.join("root.rs");
    fs::write(&src, main_rs).unwrap();
    let bin = dir.join("prog");
    let c = Command::new("rustc")
        .arg(&src)
        .arg("-o")
        .arg(&bin)
        .args(["--edition", "2021", "-A", "warnings"])
        .output()
        .expect("rustc");
    assert!(
        c.status.success(),
        "generated Rust does not compile:\n{}",
        String::from_utf8_lossy(&c.stderr)
    );
    let r = Command::new(&bin).output().unwrap();
    assert!(r.status.success());
    String::from_utf8_lossy(&r.stdout).to_string()
}

#[test]
fn range_index_into_list_formal_is_copied_into_a_list() {
    let tmp = TempDir::new().unwrap();
    write_program(tmp.path());
    let rust = generated_rust(tmp.path());
    // `count` and `Acc::add` read their list: emitted `&Vec<u8>`, so the copy is borrowed.
    assert!(
        rust.contains("count(&bytes[0..2].to_vec())"),
        "borrowed list formal:\n{rust}"
    );
    assert!(
        rust.contains("a.add(&bytes[0..4].to_vec())"),
        "method list formal:\n{rust}"
    );
    // `keep` consumes its list: emitted `Vec<u8>`, so the copy is passed by value.
    assert!(
        rust.contains("keep(bytes[1..3].to_vec())"),
        "owned list formal:\n{rust}"
    );
    assert!(
        !rust.contains("count(&bytes[0..2])"),
        "slice passed to a list formal:\n{rust}"
    );
}

#[test]
fn range_index_into_slice_formal_stays_a_borrow() {
    let tmp = TempDir::new().unwrap();
    write_program(tmp.path());
    let rust = generated_rust(tmp.path());
    assert!(
        rust.contains("view(&bytes[0..3])"),
        "`&[T]` formal borrows the range:\n{rust}"
    );
    assert!(
        rust.contains("view_vec(&bytes[0..1])"),
        "`&Vec<T>` formal borrows the range:\n{rust}"
    );
    assert!(
        !rust.contains("view(&bytes[0..3].to_vec())"),
        "`&[T]` formal must not copy:\n{rust}"
    );
    assert!(
        !rust.contains("view_vec(&bytes[0..1].to_vec())"),
        "`&Vec<T>` formal must not copy:\n{rust}"
    );
}

#[test]
fn range_index_into_list_formal_agrees_in_both_engines() {
    let tmp = TempDir::new().unwrap();
    write_program(tmp.path());
    let want = interpreted(tmp.path());
    assert_eq!(want, "2 3 14 2\n3 1 he! 4\n");
    assert_eq!(compiled(tmp.path()), want);
}
