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
    feature = "integration_tests",
))]

//! A list literal passed to a `Vec<u8>` formal takes the formal's type (ADR-0014): `vec![78_u8]`, never the fixed
//! array `[78_u8]` (rustc E0308).
//!
//! The dependency declares `scan` on two types (`Index::scan` and `Store::scan`) and a constructor function in a
//! submodule. The dependent binds the receiver from that imported function (`let mut ix = make_index(..)`): the
//! receiver's type comes from the function's declared return type, which the `use` path names, so `ix.scan(..)`
//! resolves to `Index::scan` and its `Vec<u8>` formals.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};
use tempfile::TempDir;

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn build(src: &Path, out: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_wj"))
        .args([
            "build",
            src.to_str().unwrap(),
            "-o",
            out.to_str().unwrap(),
            "--no-cargo",
        ])
        .output()
        .expect("run wj build")
}

fn text(o: &Output) -> String {
    format!(
        "{}\n{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

const DEP_MOD: &str = "pub mod store\n";

const DEP_STORE: &str = r#"
pub struct Range {
    pub start: Vec<u8>,
    pub end: Vec<u8>,
}

pub struct Store {
    pub ranges: Vec<Range>,
}

impl Store {
    pub fn scan(self, start: Vec<u8>, end: Vec<u8>, snapshot: u64) -> Vec<Range> {
        self.ranges.push(Range { start: start, end: end })
        Vec::new()
    }
}

pub struct Index {
    pub ranges: Vec<Range>,
}

impl Index {
    pub fn scan(self, t: usize, start: Vec<u8>, end: Vec<u8>) -> Vec<Range> {
        self.ranges.push(Range { start: start, end: end })
        Vec::new()
    }
}

pub fn make_index(capacity: usize) -> Index {
    Index { ranges: Vec::with_capacity(capacity) }
}

pub fn make_range(start: Vec<u8>, end: Vec<u8>) -> Range {
    Range { start: start, end: end }
}
"#;

/// Builds the two packages and returns the dependent's generated `main.rs`.
fn dependent_main_rs(root: &Path, app_main: &str) -> String {
    write(
        &root.join("dep/wj.toml"),
        "[package]\nname = \"lvx_dep\"\nversion = \"0.1.0\"\nedition = \"2025\"\n\n[lib]\n",
    );
    write(&root.join("dep/src/mod.wj"), DEP_MOD);
    write(&root.join("dep/src/store.wj"), DEP_STORE);
    write(
        &root.join("app/wj.toml"),
        "[package]\nname = \"lvx_app\"\nversion = \"0.1.0\"\nedition = \"2025\"\n\n[dependencies]\nlvx_dep = { path = \"../dep\" }\n",
    );
    write(&root.join("app/src/main.wj"), app_main);
    let out = root.join("app_out");
    let built = build(&root.join("app/src"), &out);
    assert!(
        built.status.success(),
        "dependent package must transpile:\n{}",
        text(&built)
    );
    fs::read_to_string(out.join("main.rs")).expect("main.rs")
}

#[test]
fn list_literal_into_dependency_method_vec_formal_is_vec() {
    let tmp = TempDir::new().expect("tempdir");
    let main_rs = dependent_main_rs(
        tmp.path(),
        r#"
use lvx_dep::store::Range
use lvx_dep::store::make_index

fn count(t: usize) -> usize {
    let mut ix = make_index(4)
    let rows: Vec<Range> = ix.scan(t, [78], [79])
    rows.len()
}

fn main() {
    println("${count(0)}")
}
"#,
    );
    assert!(
        main_rs.contains("ix.scan(t, vec![78_u8], vec![79_u8])"),
        "list literals into `Vec<u8>` formals of a dependency's method must be `vec!`:\n{main_rs}"
    );
    assert!(
        !main_rs.contains("[78_u8], [79_u8]"),
        "no fixed arrays into `Vec<u8>` formals:\n{main_rs}"
    );
}

/// `use dep::module` then `module::make_index(..)`: the module import names the function as well.
#[test]
fn list_literal_into_dependency_method_after_module_qualified_constructor_is_vec() {
    let tmp = TempDir::new().expect("tempdir");
    let main_rs = dependent_main_rs(
        tmp.path(),
        r#"
use lvx_dep::store

fn count(t: usize) -> usize {
    let mut ix = store::make_index(4)
    ix.scan(t, [80], [81]).len()
}

fn main() {
    println("${count(0)}")
}
"#,
    );
    assert!(
        main_rs.contains("ix.scan(t, vec![80_u8], vec![81_u8])"),
        "list literals into `Vec<u8>` formals of a dependency's method must be `vec!`:\n{main_rs}"
    );
    // The call-site boundary check reads the same import resolver as type inference: `store::make_index` is the
    // dependency's declared `make_index`, never a missing boundary signature, and its `usize` formal types the `4`.
    assert!(!main_rs.contains("compile_error!"), "{main_rs}");
    assert!(main_rs.contains("store::make_index(4_usize)"), "{main_rs}");
}

/// `use dep::module::f as alias`: the alias names the dependency's function, so `mk(4)` types the receiver.
#[test]
fn list_literal_into_dependency_method_after_aliased_constructor_is_vec() {
    let tmp = TempDir::new().expect("tempdir");
    let main_rs = dependent_main_rs(
        tmp.path(),
        r#"
use lvx_dep::store::Range
use lvx_dep::store::make_index as mk

fn count(t: usize) -> usize {
    let mut ix = mk(4)
    let rows: Vec<Range> = ix.scan(t, [78], [79])
    rows.len()
}

fn main() {
    println("${count(0)}")
}
"#,
    );
    assert!(
        main_rs.contains("ix.scan(t, vec![78_u8], vec![79_u8])"),
        "list literals into `Vec<u8>` formals of a dependency's method must be `vec!`:\n{main_rs}"
    );
}

/// `use dep::module as alias` then `alias::f(..)`: the aliased module import names the function for type inference
/// and for the call-site boundary check alike.
#[test]
fn list_literal_into_dependency_method_after_aliased_module_constructor_is_vec() {
    let tmp = TempDir::new().expect("tempdir");
    let main_rs = dependent_main_rs(
        tmp.path(),
        r#"
use lvx_dep::store as sto

fn count(t: usize) -> usize {
    let mut ix = sto::make_index(4)
    ix.scan(t, [80], [81]).len()
}

fn main() {
    println("${count(0)}")
}
"#,
    );
    assert!(
        main_rs.contains("ix.scan(t, vec![80_u8], vec![81_u8])"),
        "list literals into `Vec<u8>` formals of a dependency's method must be `vec!`:\n{main_rs}"
    );
    assert!(!main_rs.contains("compile_error!"), "{main_rs}");
    assert!(main_rs.contains("sto::make_index(4_usize)"), "{main_rs}");
}

/// A dependency's free function with `Vec<u8>` formals. A control: it is green on the base as well.
#[test]
fn list_literal_into_dependency_free_function_vec_formal_is_vec() {
    let tmp = TempDir::new().expect("tempdir");
    let main_rs = dependent_main_rs(
        tmp.path(),
        r#"
use lvx_dep::store::make_range

fn width() -> usize {
    let r = make_range([1, 2], [3])
    r.start.len() + r.end.len()
}

fn main() {
    println("${width()}")
}
"#,
    );
    assert!(
        main_rs.contains("make_range(vec![1_u8, 2_u8], vec![3_u8])"),
        "list literals into a dependency function's `Vec<u8>` formals must be `vec!`:\n{main_rs}"
    );
}

/// The same shape inside one package: a method on a type of this package, with a homonym on another type. A control:
/// it is green on the base as well.
#[test]
fn list_literal_into_same_crate_method_vec_formal_is_vec() {
    let tmp = TempDir::new().expect("tempdir");
    let root = tmp.path();
    write(
        &root.join("solo/wj.toml"),
        "[package]\nname = \"lvx_solo\"\nversion = \"0.1.0\"\nedition = \"2025\"\n",
    );
    write(
        &root.join("solo/src/main.wj"),
        &format!(
            "{DEP_STORE}\nfn count(t: usize) -> usize {{\n    let mut ix = make_index(4)\n    let rows: Vec<Range> = ix.scan(t, [82], [83])\n    rows.len()\n}}\n\nfn main() {{\n    println(\"${{count(0)}}\")\n}}\n"
        ),
    );
    let out = root.join("solo_out");
    let built = build(&root.join("solo/src"), &out);
    assert!(
        built.status.success(),
        "package must transpile:\n{}",
        text(&built)
    );
    let main_rs = fs::read_to_string(out.join("main.rs")).expect("main.rs");
    assert!(
        main_rs.contains("ix.scan(t, vec![82_u8], vec![83_u8])"),
        "list literals into `Vec<u8>` formals of a same-package method must be `vec!`:\n{main_rs}"
    );
}

// A binding named like the imported function (a parameter, a local, a match binding or a closure parameter) is the
// callee: the `use` does not name it. Each fixture is built with and without the `use` line, and the emitted call on
// the receiver must be the same in both. With the import read through the binding, `st` would take the imported
// function's return type (`Index`) and `scan` would bind to `Index::scan`, another declaration than the one called.

const FRESH: &str =
    "fn fresh(n: usize) -> Store {\n    Store { ranges: Vec::with_capacity(n) }\n}\n";

/// The `st.scan(..)` lines of the dependent built from `body`, with and without `use lvx_dep::store::make_index`.
fn scan_lines_with_and_without_import(body: &str) -> (Vec<String>, Vec<String>) {
    let lines = |import: &str| {
        let tmp = TempDir::new().expect("tempdir");
        let main_rs = dependent_main_rs(
            tmp.path(),
            &format!("use lvx_dep::store::Store\n{import}\n{FRESH}\n{body}"),
        );
        let scans: Vec<String> = main_rs
            .lines()
            .filter(|l| l.contains("st.scan("))
            .map(str::to_string)
            .collect();
        assert!(!scans.is_empty(), "no `st.scan(` line:\n{main_rs}");
        scans
    };
    (lines("use lvx_dep::store::make_index"), lines(""))
}

fn assert_binding_shadows_import(kind: &str, body: &str) {
    let (with_import, without_import) = scan_lines_with_and_without_import(body);
    assert_eq!(
        with_import, without_import,
        "a {kind} named `make_index` shadows `use lvx_dep::store::make_index`: the import must not change the call"
    );
}

#[test]
fn closure_parameter_shadows_imported_function() {
    assert_binding_shadows_import(
        "closure parameter",
        r#"
fn run(f: fn(fn(usize) -> Store) -> usize, b: fn(usize) -> Store) -> usize {
    f(b)
}

fn main() {
    let n = run(|make_index: fn(usize) -> Store| {
        let mut st = make_index(4)
        st.scan([78], [79], 5).len()
    }, fresh)
    println("${n}")
}
"#,
    );
}

#[test]
fn function_parameter_shadows_imported_function() {
    assert_binding_shadows_import(
        "function parameter",
        r#"
fn count(make_index: fn(usize) -> Store) -> usize {
    let mut st = make_index(4)
    st.scan([78], [79], 5).len()
}

fn main() {
    println("${count(fresh)}")
}
"#,
    );
}

#[test]
fn local_binding_shadows_imported_function() {
    assert_binding_shadows_import(
        "local",
        r#"
fn count() -> usize {
    let make_index = |n: usize| Store { ranges: Vec::with_capacity(n) }
    let mut st = make_index(4)
    st.scan([78], [79], 5).len()
}

fn main() {
    println("${count()}")
}
"#,
    );
}

#[test]
fn match_binding_shadows_imported_function() {
    assert_binding_shadows_import(
        "match binding",
        r#"
fn count(maker: Option<fn(usize) -> Store>) -> usize {
    match maker {
        Some(make_index) => {
            let mut st = make_index(4)
            st.scan([78], [79], 5).len()
        }
        None => 0,
    }
}

fn main() {
    println("${count(Some(fresh))}")
}
"#,
    );
}
