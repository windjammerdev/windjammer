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

//! A list of untyped integer literals whose width a later use fixes (`add(p.0, ..)` with `id: u64`, a `u64`
//! struct field) is printed at that width (`vec![1_u64]`). A copy of the binding (`let mut all = a`) has the
//! same type: it must not be ascribed a type rebuilt from the `int` default (`let mut all: Vec<i64> = a`, E0308,
//! then E0271/E0277 at `all.extend(b)`), and a tuple field read (`p.0`) of such a list's element is that field of
//! the tuple literal, so the use's width reaches the literal. Both engines print the same output, and rustc
//! accepts the generated Rust.

use std::fs;
use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

const WJ: &str = env!("CARGO_BIN_EXE_wj");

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

/// Build `dir` to Rust, compile `main.rs` with rustc, run it, and return its stdout.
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
    let main_rs = fs::read_to_string(out.join("main.rs")).expect("main.rs");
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
        "generated Rust does not compile:\n{}\n--- main.rs ---\n{main_rs}",
        String::from_utf8_lossy(&c.stderr)
    );
    let r = Command::new(&bin).output().unwrap();
    assert!(r.status.success());
    String::from_utf8_lossy(&r.stdout).to_string()
}

fn both_engines(src: &str, want: &str) {
    let tmp = TempDir::new().unwrap();
    fs::write(tmp.path().join("main.wj"), src).unwrap();
    assert_eq!(interpreted(tmp.path()), want, "interpreter output");
    assert_eq!(compiled(tmp.path()), want, "compiled output");
}

#[test]
fn tuple_vec_read_by_field_then_copied_and_extended() {
    both_engines(
        r#"
fn add(id: u64, s: string) {
    println("${id} ${s}")
}

fn main() {
    let a = vec![(1, "x"), (2, "y")]
    let b = vec![(3, "z")]
    for p in &a {
        add(p.0, p.1)
    }
    let mut all = a
    all.extend(b)
    let mut i = 0
    while i < all.len() {
        add(all[i].0, all[i].1)
        i += 1
    }
}
"#,
        "1 x\n2 y\n1 x\n2 y\n3 z\n",
    );
}

#[test]
fn tuple_list_read_by_field_then_copied_and_extended() {
    both_engines(
        r#"
fn add(id: u64, s: string) {
    println("${id} ${s}")
}

fn main() {
    let a = [(1, "x"), (2, "y")]
    let b = [(3, "z")]
    for p in &a {
        add(p.0, p.1)
    }
    let mut all = a
    all.extend(b)
    for p in &all {
        add(p.0, p.1)
    }
}
"#,
        "1 x\n2 y\n1 x\n2 y\n3 z\n",
    );
}

#[test]
fn plain_vec_copied_twice_then_extended() {
    both_engines(
        r#"
fn take_u64(x: u64) {
    println("${x}")
}

fn main() {
    let a = vec![1, 2]
    take_u64(a[0])
    let c = a
    take_u64(c[1])
    let mut d = c
    d.extend(vec![3])
    take_u64(d[2])
}
"#,
        "1\n2\n3\n",
    );
}

#[test]
fn vec_element_stored_in_u64_struct_field_then_copied_and_extended() {
    both_engines(
        r#"
struct Rec {
    id: u64,
}

fn main() {
    let a = vec![7, 8]
    let r = Rec { id: a[0] }
    let mut c = a
    c.extend(vec![9])
    let last = Rec { id: c[2] }
    println("${r.id} ${c.len()} ${last.id}")
}
"#,
        "7 3 9\n",
    );
}
