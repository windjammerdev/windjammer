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
//! NUM-FIELD-DECLARED: a number written where a declaration gives its type has that type in the generated Rust.
//! Three declarations were not read: a tuple struct's fields (`struct Id(u64)`: the 4 of `Id(4)` was printed `4_i64`), a
//! container's part that holds a struct beside a number (`Vec<(u64, Row)>`: the 7 of `[(7, row)]` was printed `7_i64`),
//! and a tuple's element read by position (`let pair: (u64, u64)`: the 0 of `if c { pair.0 } else { 0 }` was printed
//! `0_i32`). A length compared with a `u64` field was converted on both sides (`page.size as usize == (v.len() as u64)`).
//! Each is E0308 in the generated Rust. Every program here runs interpreted and compiled and must print the same.

use std::fs;
use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

const WJ: &str = env!("CARGO_BIN_EXE_wj");

/// Each integer type with a value near its limit: above the `i32` range where the type has one, above `i64`'s for `u64`.
const WIDTHS: [(&str, &str); 6] = [
    ("i32", "2147483600"),
    ("i64", "9223372036854775000"),
    ("u32", "4294967200"),
    ("u64", "5000000000"),
    ("u64", "18446744073709551000"),
    ("usize", "5000000000"),
];

fn write(dir: &Path, files: &[(&str, String)]) {
    fs::create_dir_all(dir).unwrap();
    for (name, body) in files {
        fs::write(dir.join(name), body).unwrap();
    }
}

/// Runs `files` (a `main.wj` and its modules) interpreted and compiled, and expects `expected` from both. Returns the
/// generated `main.rs`.
fn both(files: &[(&str, String)], expected: &str) -> String {
    let tmp = TempDir::new().unwrap();
    let (dir, out) = (tmp.path().join("p"), tmp.path().join("out"));
    write(&dir, files);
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
    assert_eq!(String::from_utf8_lossy(&o.stdout), expected, "interpreted");

    let b = Command::new(WJ)
        .arg("build")
        .arg(&dir)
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
        "generated Rust does not compile:\n{}\n{main_rs}",
        String::from_utf8_lossy(&c.stderr)
    );
    let r = Command::new(&bin).output().unwrap();
    assert_eq!(
        String::from_utf8_lossy(&r.stdout),
        expected,
        "compiled\n{main_rs}"
    );
    main_rs
}

/// One program for every width: `$T` is the type and `$V` the value.
fn every_width(program: &str, expected: &str) {
    for (ty, value) in WIDTHS {
        let main_rs = both(
            &[("main.wj", program.replace("$T", ty).replace("$V", value))],
            &expected.replace("$V", value),
        );
        assert!(
            main_rs.contains(&format!("{value}_{ty}")),
            "`{value}` is written as a `{ty}`:\n{main_rs}"
        );
    }
}

/// The smallest program: the 4 is a `u64`, because `Id` says so.
#[test]
fn a_tuple_struct_field_gives_its_number_its_type() {
    let main_rs = both(
        &[(
            "main.wj",
            "struct Id(u64)\n\nfn main() {\n    println(\"${Id(4).0}\")\n}\n".to_string(),
        )],
        "4\n",
    );
    assert!(main_rs.contains("Id(4_u64)"), "{main_rs}");
}

#[test]
fn a_tuple_struct_is_built_at_every_width() {
    every_width(
        r#"struct Id($T)
struct Named($T, string)
struct Holder { id: Id, ids: Vec<Id> }

impl Id {
    fn next(self) -> Id { Id(self.0 + 1) }
}

const FIRST: $T = 7

fn read(id: Id) -> $T { id.0 }
fn made() -> Id { Id($V) }
fn maybe(yes: bool) -> Option<Id> {
    if yes { Some(Id(3)) } else { None }
}

fn main() {
    let a = Id($V)
    println("${a.0}")
    println("${read(Id($V))} ${made().0} ${Id(4).next().0} ${Id(FIRST).0 + 1}")
    println("${a.0 == $V} ${Id(4).0 == 4} ${2 + Id(4).0}")
    let named = Named($V, "n")
    println("${named.0} ${named.1}")
    let h = Holder { id: Id($V), ids: [Id(1), Id($V)] }
    println("${h.id.0} ${h.ids[1].0}")
    match maybe(true) {
        Some(id) => println("${id.0}"),
        None => println("none"),
    }
}
"#,
        "$V\n$V $V 5 8\ntrue true 6\n$V n\n$V $V\n3\n",
    );
}

/// A struct beside the number hides the number's type in no container: a list, an option, a result, a map, a field, an
/// enum's payload, a list of lists.
#[test]
fn a_number_beside_a_struct_keeps_its_declared_type() {
    every_width(
        r#"use std::collections::HashMap

struct Row { n: $T, label: string }
struct Table { rows: Vec<($T, Row)> }
enum Event { Load(Vec<($T, Row)>), Stop }

fn row() -> Row { Row { n: 3, label: "r" } }
fn first(rows: Vec<($T, Row)>) -> $T { rows[0].0 }
fn both(rows: Vec<($T, $T, Row)>) -> $T { rows[0].1 }
fn nested(rows: Vec<Vec<($T, Row)>>) -> $T { rows[0][0].0 }
fn keyed(rows: Vec<(string, ($T, Row))>) -> $T { rows[0].1.0 }
fn listed(rows: Vec<(Vec<$T>, Row)>) -> $T { rows[0].0[1] }
fn chosen(row: Option<($T, Row)>) -> $T {
    match row {
        Some(r) => r.0,
        None => 0,
    }
}
fn loaded() -> Vec<($T, Row)> { [($V, row())] }
fn checked(ok: bool) -> Result<($T, Row), string> {
    if ok { Ok(($V, row())) } else { Err("no") }
}

fn main() {
    let rows: Vec<($T, Row)> = [($V, row())]
    println("${first(rows)} ${first([($V, row())])} ${first(loaded())}")
    println("${both([(1, $V, row())])} ${nested([[($V, row())]])}")
    println("${keyed([("k", ($V, row()))])} ${listed([([1, $V], row())])}")
    println("${chosen(Some(($V, row())))} ${chosen(None)}")
    match checked(true) {
        Ok(r) => println("${r.0}"),
        Err(e) => println("${e}"),
    }
    let t = Table { rows: [($V, row())] }
    println("${t.rows[0].0}")
    match Event::Load([($V, row())]) {
        Event::Load(r) => println("${r[0].0}"),
        Event::Stop => println("stop"),
    }
    let n = match Event::Load([(9, row())]) {
        Event::Load(r) => r[0].0 + 1,
        Event::Stop => 0,
    }
    println("${n}")
    let mut m: HashMap<string, ($T, Row)> = HashMap::new()
    m.insert("k", ($V, row()))
    println("${m["k"].0}")
}
"#,
        "$V $V $V\n$V $V\n$V $V\n$V 0\n$V\n$V\n$V\n10\n$V\n",
    );
}

/// `pair.0` is the tuple's element, so the number in the other branch has that element's type, wherever the tuple is from.
#[test]
fn a_number_beside_a_tuple_element_takes_the_elements_type() {
    every_width(
        r#"struct Row { n: $T }
enum Event { Load(Vec<($T, Row)>), One(($T, Row)), Stop }

fn pick(c: bool, pair: ($T, string)) -> $T {
    let n = if c { pair.0 } else { 1 }
    n
}

fn show(c: bool, x: $T) {
    let pair: ($T, u8) = (x, 200)
    let pairs: Vec<($T, $T)> = [(x, 6)]
    let rows: Vec<($T, Row)> = [(x, Row { n: 7 })]
    let made = (x, "made")
    let plain = (8, "plain")
    let a = if c { pair.0 } else { 1 }
    let b = if c { pair.1 } else { 2 }
    let d = if c { pairs[0].0 } else { 3 }
    let e = if c { rows[0].0 } else { 4 }
    let f = if c { rows[0].1.n } else { 5 }
    let g = if c { made.0 } else { 6 }
    let h = if c { plain.0 } else { 9 }
    println("${a} ${b} ${d} ${e} ${f} ${g} ${h} ${plain.0 + 1} ${pick(c, (x, "p"))}")
}

fn main() {
    show(true, $V)
    show(false, $V)
    let event = Event::Load([(8, Row { n: 1 })])
    let n = match event {
        Event::Load(rows) => rows[0].0,
        _ => 0,
    }
    let one = match Event::One(($V, Row { n: 1 })) {
        Event::One((k, _)) => k,
        _ => 0,
    }
    println("${n} ${one}")
}
"#,
        "$V 200 $V $V 7 $V 8 9 $V\n1 2 3 4 5 6 9 9 1\n8 $V\n",
    );
}

/// A tuple nothing declares keeps the width of its own numbers, whatever its elements are compared with or passed to.
#[test]
fn a_tuple_without_a_declared_type_keeps_its_width() {
    let main = r#"fn main() {
    let mut rows = [(5000000000, "c"), (1, "b")]
    rows.sort_by(|a, b| a.0.cmp(&b.0))
    println("${rows[0].0} ${rows[1].0}")
    let pair = (2, "a")
    println("${pair.0 == rows.len()} ${pair.0.cmp(&3) == pair.0.cmp(&4)}")
}
"#;
    let main_rs = both(
        &[("main.wj", main.to_string())],
        "1 5000000000\ntrue true\n",
    );
    assert!(main_rs.contains("(5000000000_i64, "), "{main_rs}");
}

/// NUM-USIZE-TO-INT: `v.len()` compared with a `u64` field, tuple element or parameter is converted to `u64`, once.
#[test]
fn a_length_compared_with_a_u64_value_is_converted_once() {
    let main = r#"struct Page { size: u64 }

fn full(size: u64, items: Vec<int>) -> bool { size == items.len() }
fn over(size: u64, items: Vec<int>) -> bool { items.len() > size }

fn main() {
    let items = [1, 2]
    let page = Page { size: 2 }
    let pair: (u64, Page) = (3, Page { size: 1 })
    println("${page.size == items.len()} ${items.len() == page.size} ${items.len() < page.size}")
    println("${pair.0 == items.len()} ${pair.0 > items.len()} ${pair.1.size < items.len()}")
    println("${full(2, items)} ${over(1, items)}")
}
"#;
    both(
        &[("main.wj", main.to_string())],
        "true true false\nfalse true true\ntrue true\n",
    );
}

/// Declarations in another file, with two structs of one name: each constructor has its own struct's width.
#[test]
fn a_tuple_struct_of_another_module_keeps_its_own_width() {
    let main = r#"mod wide
mod narrow

use wide::Id
use wide::Row
use wide::first

fn main() {
    println("${Id(5000000000).0} ${wide::made().0} ${narrow::made().0} ${narrow::Id(250).0}")
    println("${first([(5000000000, Row { n: 1 })])}")
}
"#;
    let wide = "pub struct Id(u64)\npub struct Row { n: u64 }\npub fn made() -> Id { Id(6000000000) }\npub fn first(rows: Vec<(u64, Row)>) -> u64 { rows[0].0 }\n";
    let narrow = "pub struct Id(u8)\npub fn made() -> Id { Id(200) }\n";
    both(
        &[
            ("main.wj", main.to_string()),
            ("wide.wj", wide.to_string()),
            ("narrow.wj", narrow.to_string()),
        ],
        "5000000000 6000000000 200 250\n5000000000\n",
    );
}

/// The same in nested modules of one file: the import, the module's own name and a written path each name one struct.
#[test]
fn same_named_tuple_structs_of_two_nested_modules_keep_their_widths() {
    let main = r#"mod wide {
    pub struct Id(u64)
    pub fn made() -> Id { Id(6000000000) }
}

mod narrow {
    pub struct Id(u8)
    pub fn made() -> Id { Id(200) }
}

use wide::Id

fn main() {
    println("${Id(5000000000).0} ${wide::Id(7).0} ${narrow::Id(250).0}")
    println("${wide::made().0} ${narrow::made().0}")
}
"#;
    both(
        &[("main.wj", main.to_string())],
        "5000000000 7 250\n6000000000 200\n",
    );
}

/// A generic parameter beside a number is a name, not a type: the number is typed and the parameter's value keeps its own.
#[test]
fn a_type_parameter_beside_a_number_does_not_type_its_value() {
    let main = r#"struct Tagged<T>(T, u32)

enum Batch<T> { Full(Vec<(T, u32)>), Empty }

fn second<T>(pairs: Vec<(T, u32)>) -> u32 { pairs[0].1 }

fn main() {
    let big: u64 = 5000000000
    let t = Tagged(big, 4294967200)
    println("${t.0} ${t.1}")
    println("${second([(big, 7)])} ${second([("a", 4294967200)])}")
    let batch = Batch::Full([(big, 4294967200)])
    match batch {
        Batch::Full(pairs) => println("${pairs[0].0} ${pairs[0].1}"),
        Batch::Empty => println("empty"),
    }
}
"#;
    both(
        &[("main.wj", main.to_string())],
        "5000000000 4294967200\n7 4294967200\n5000000000 4294967200\n",
    );
}

/// Declarations in a package: its `metadata.json` lists a tuple struct's fields by position, so the constructor's number
/// has the declared type in the program that uses the package.
#[test]
fn a_tuple_struct_of_a_package_gives_its_number_its_type() {
    let tmp = TempDir::new().unwrap();
    let (package, app) = (tmp.path().join("ids"), tmp.path().join("app"));
    let ids = "pub struct Id(u64)\npub struct Named(u32, string)\npub struct Row { n: u64 }\npub fn read(id: Id) -> u64 { id.0 }\npub fn first(rows: Vec<(u64, Row)>) -> u64 { rows[0].0 }\n";
    write(&package, &[("ids.wj", ids.to_string())]);
    let main = r#"use ids_pkg::Id
use ids_pkg::Named
use ids_pkg::Row
use ids_pkg::first
use ids_pkg::read

fn main() {
    let n = Named(4294967200, "n")
    println("${read(Id(5000000000))} ${n.0} ${first([(7, Row { n: 1 })])}")
}
"#;
    write(&app, &[("main.wj", main.to_string())]);
    let wj = |args: &[&str]| {
        let o = Command::new(WJ)
            .args(args)
            .current_dir(tmp.path())
            .output()
            .expect("wj build");
        assert!(
            o.status.success(),
            "wj {args:?} failed:\n{}",
            String::from_utf8_lossy(&o.stderr)
        );
    };
    wj(&[
        "build",
        "ids",
        "--output",
        "ids_out",
        "--library",
        "--no-cargo",
        "--module-file",
    ]);
    wj(&[
        "build",
        "app/main.wj",
        "--output",
        "app_out",
        "--no-cargo",
        "--metadata",
        "ids_pkg=ids_out/metadata.json",
    ]);
    let main_rs = fs::read_to_string(tmp.path().join("app_out/main.rs")).expect("main.rs");
    for expected in ["Id(5000000000_u64)", "Named(4294967200_u32,", "(7_u64, Row"] {
        assert!(main_rs.contains(expected), "`{expected}` in:\n{main_rs}");
    }
}
