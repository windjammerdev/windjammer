#![cfg(any(
    not(any(
        feature = "parser_tests",
        feature = "analyzer_tests",
        feature = "codegen_tests",
        feature = "interpreter_tests",
        feature = "conformance_tests",
        feature = "integration_tests",
    )),
    feature = "conformance_tests",
    feature = "integration_tests",
))]

//! A method call links to the method of its receiver's type, whatever expression makes the receiver: an element, what a
//! pattern binds, a closure's parameter, a call's result, a bound. `Grid::set` writes its argument and `Row::set` reads it,
//! so a call that links by the name `set` alone loses the write or doesn't compile. Each program must pass `wj check` and
//! print the same text interpreted and compiled; the expected text is written from the program's source.

use std::fs;
use std::path::Path;
use std::process::Command;

fn wj(dir: &Path, args: &[&str]) -> (bool, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_wj"))
        .args(args)
        .env("WJ_CARGO_TARGET_ROOT", dir.join(".cacheroot"))
        .current_dir(dir)
        .output()
        .expect("wj runs");
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// `target` (a file, or `.` for a package) passes `wj check` and prints `expected` in both engines.
fn prints(dir: &Path, target: &str, expected: &str) {
    let (ok, stdout, stderr) = wj(dir, &["check", target]);
    assert!(ok, "wj check refuses a valid program:\n{stdout}{stderr}");
    for engine in ["--interpret", "--compiled"] {
        let (ok, stdout, stderr) = wj(dir, &["run", engine, target]);
        assert!(ok, "wj run {engine} fails:\n{stdout}{stderr}");
        // a compiled package may first say that it wrote its `mod.rs`
        let printed: String = stdout
            .split_inclusive('\n')
            .filter(|l| !l.contains("Generated mod.rs"))
            .collect();
        assert_eq!(printed, expected, "wj run {engine}");
    }
}

/// `Grid::set` writes its argument; `Row::set` only reads it and nothing calls it.
const TYPES: &str = "struct Cell { v: int }
struct Grid { k: int }
impl Grid { fn set(self, c: Cell) { c.v = self.k } }
struct Row { k: int }
impl Row { fn set(self, c: Cell) -> int { c.v + self.k } }
struct Table { rows: Vec<Grid> }
";

/// Every body of `fn write(t: Table, c: Cell)` leaves 7 in the caller's `c`; `decls` are the declarations they use.
fn each_writes_seven(decls: &str, bodies: &[&str]) {
    let mut source = format!("{TYPES}{decls}\n");
    for (i, body) in bodies.iter().enumerate() {
        source += &format!("fn write{i}(t: Table, c: Cell) {{\n    {body}\n}}\n");
    }
    source += "fn main() {\n    let t = Table { rows: [Grid { k: 7 }] }\n";
    for i in 0..bodies.len() {
        source += &format!("    let mut c{i} = Cell {{ v: 1 }}\n    write{i}(t, c{i})\n    println(\"{i} ${{c{i}.v}}\")\n");
    }
    source += "}\n";
    let expected: String = (0..bodies.len()).map(|i| format!("{i} 7\n")).collect();
    let tmp = tempfile::tempdir().unwrap();
    fs::write(tmp.path().join("p.wj"), source).unwrap();
    prints(tmp.path(), "p.wj", &expected);
}

/// The issue's program: with `Row::set` absent, the name alone found `Grid::set`; an unused `Row` must change nothing.
#[test]
fn an_unused_type_with_the_method_name_changes_nothing() {
    let body = "match t.rows.get(0) { Some(r) => r.set(c), None => {} }";
    let main = "fn main() {
    let mut c = Cell { v: 1 }
    let t = Table { rows: [Grid { k: 7 }] }
    write(t, c)
    println(\"${c.v}\")
}
";
    let with_row = format!("{TYPES}fn write(t: Table, c: Cell) {{ {body} }}\n{main}");
    let without_row: String = with_row
        .split_inclusive('\n')
        .filter(|l| !l.contains("Row"))
        .collect();
    for source in [without_row, with_row] {
        let tmp = tempfile::tempdir().unwrap();
        fs::write(tmp.path().join("p.wj"), source).unwrap();
        prints(tmp.path(), "p.wj", "7\n");
    }
}

#[test]
fn an_element_and_what_a_pattern_binds() {
    each_writes_seven(
        "enum Shape { Big(Grid), Small { g: Grid }, Dot }
fn put(s: Shape, c: Cell) {
    match s { Shape::Big(g) => g.set(c), Shape::Small { g } => g.set(c), Shape::Dot => {} }
}",
        &[
            "t.rows[0].set(c)",
            "if let Some(r) = t.rows.first() { r.set(c) }",
            "if let Some(r) = t.rows.last() { r.set(c) }",
            "let g = match t.rows.get(0) { None => return, Some(r) => r }
    g.set(c)",
            "for r in t.rows { r.set(c) }",
            "for (i, r) in t.rows.enumerate() { if i == 0 { r.set(c) } }",
            "let pair = (Grid { k: 7 }, 2)
    pair.0.set(c)",
            "let (g, n) = (Grid { k: 7 }, 2)
    if n == 2 { g.set(c) }",
            "put(Shape::Big(Grid { k: 7 }), c)",
            "put(Shape::Small { g: Grid { k: 7 } }, c)",
        ],
    );
}

#[test]
fn a_closure_parameter_and_an_adapter_chain() {
    each_writes_seven(
        "struct Held { g: Grid }",
        &[
            "for r in t.rows.filter(|r| r.k > 0) { r.set(c) }",
            "let held = [Held { g: Grid { k: 7 } }]
    for g in held.map(|h| h.g.clone()) { g.set(c) }",
            "let make = |k: int| Grid { k: k }
    make(7).set(c)",
        ],
    );
}

#[test]
fn a_value_made_by_a_call_or_a_block() {
    each_writes_seven(
        "use std::collections::HashMap
fn pick<T: Clone>(xs: Vec<T>) -> T { xs[0].clone() }
fn must<T>(r: Result<T, string>) -> T { match r { Ok(v) => v, Err(e) => panic(e) } }
fn split() -> Result<Grid, string> { Ok(Grid { k: 7 }) }",
        &[
            "let r = pick(t.rows)
    r.set(c)",
            "must(split()).set(c)",
            "let g = Box::new(Grid { k: 7 })
    g.set(c)",
            "let g = t.rows[0].clone()
    g.set(c)",
            "let g = if t.rows.len() > 5 { Grid { k: 1 } } else { Grid { k: 7 } }
    g.set(c)",
            "let g = t.rows.get(0).cloned().unwrap_or(Grid { k: 1 })
    g.set(c)",
            "let mut m = HashMap::new()
    m.insert(\"a\", Grid { k: 7 })
    if let Some(g) = m.get(\"a\") { g.set(c) }",
            "let mut xs = []
    xs.push(Grid { k: 7 })
    for x in xs { x.set(c) }",
        ],
    );
}

/// A bound and a trait object: the trait's method, also one that a required trait declares; not `Other`'s, which read.
#[test]
fn a_bound_and_a_trait_object() {
    each_writes_seven(
        "trait Named { fn name(self, c: Cell) }
trait Put: Named { fn put(self, c: Cell) }
impl Named for Grid { fn name(self, c: Cell) { c.v = self.k - 1 } }
impl Put for Grid { fn put(self, c: Cell) { c.v += 1 } }
struct Other { k: int }
impl Other {
    fn name(self, c: Cell) -> int { c.v + self.k }
    fn put(self, c: Cell) -> int { c.v + self.k }
}
fn bound<T: Put>(p: T, c: Cell) {
    p.name(c)
    p.put(c)
}
fn object(p: dyn Put, c: Cell) {
    p.name(c)
    p.put(c)
}",
        &["bound(Grid { k: 7 }, c)", "object(Grid { k: 7 }, c)"],
    );
}

/// A trait implemented for a built-in type, called on a value and on a number written in place.
#[test]
fn an_impl_for_a_builtin_type_compiles() {
    let source = "struct Cell { v: int }
trait Put { fn put(self, c: Cell) }
impl Put for int { fn put(self, c: Cell) { c.v = self + 0 } }
impl Put for string { fn put(self, c: Cell) { c.v = self.len() as int } }
impl Put for Vec<int> { fn put(self, c: Cell) { c.v = self[0] } }
struct Other { k: int }
impl Other { fn put(self, c: Cell) -> int { c.v + self.k } }
fn number(c: Cell) {
    let n: int = 7
    n.put(c)
}
fn literal(c: Cell) { 8.put(c) }
fn list(c: Cell) {
    let n = [9, 8]
    n.put(c)
}
fn text(c: Cell) {
    let s = \"ten chars.\"
    s.put(c)
}
fn main() {
    let mut c = Cell { v: 1 }
    number(c)
    println(\"${c.v}\")
    literal(c)
    println(\"${c.v}\")
    list(c)
    println(\"${c.v}\")
    text(c)
    println(\"${c.v}\")
}
";
    let tmp = tempfile::tempdir().unwrap();
    fs::write(tmp.path().join("p.wj"), source).unwrap();
    let (ok, stdout, stderr) = wj(tmp.path(), &["run", "--compiled", "p.wj"]);
    assert!(ok, "wj run --compiled fails:\n{stdout}{stderr}");
    assert_eq!(stdout, "7\n8\n9\n10\n");
}

/// The types, the functions and the trait that another file or another package declares.
const SHAPES: &str = "pub struct Cell { pub v: int }
pub struct Grid { pub k: int }
impl Grid { pub fn set(self, c: Cell) { c.v = self.k } }
pub struct Row { pub k: int }
impl Row { pub fn set(self, c: Cell) -> int { c.v + self.k } }
pub struct Table { pub rows: Vec<Grid>, pub main: Grid }
impl Table { pub fn top(self) -> Option<Grid> { self.rows.first().cloned() } }
pub fn table() -> Table { Table { rows: [Grid { k: 7 }], main: Grid { k: 7 } } }
pub enum Shape { Big(Grid), Small { g: Grid }, Dot }
pub fn small() -> Shape { Shape::Small { g: Grid { k: 7 } } }
pub trait Put { fn put(self, c: Cell) }
impl Put for Grid { fn put(self, c: Cell) { c.v = self.k } }
";

/// `src/main.wj` of a package in `dir`, which finds `SHAPES` under the name `shapes`: every write leaves 7.
fn main_over_shapes_prints_seven(dir: &Path) {
    let bodies = [
        "t.main.set(c)",
        "t.rows[0].set(c)",
        "table().rows[0].set(c)",
        "match t.rows.get(0) { Some(r) => r.set(c), None => {} }",
        "for r in t.rows { r.set(c) }",
        "if let Some(r) = t.top() { r.set(c) }",
        "match Shape::Big(Grid { k: 7 }) { Shape::Big(g) => g.set(c), Shape::Small { g } => g.set(c), Shape::Dot => {} }",
        "match small() { Shape::Big(g) => g.set(c), Shape::Small { g } => g.set(c), Shape::Dot => {} }",
        "bound(t.rows[0].clone(), c)",
    ];
    let mut main = "use shapes::{Cell, Grid, Put, Shape, Table, small, table}
fn bound<T: Put>(p: T, c: Cell) { p.put(c) }
"
    .to_string();
    for (i, body) in bodies.iter().enumerate() {
        main += &format!("fn write{i}(t: Table, c: Cell) {{ {body} }}\n");
    }
    main += "fn main() {\n    let t = table()\n";
    for i in 0..bodies.len() {
        main += &format!("    let mut c{i} = Cell {{ v: 1 }}\n    write{i}(t, c{i})\n    println(\"{i} ${{c{i}.v}}\")\n");
    }
    main += "}\n";
    fs::write(dir.join("src/main.wj"), main).unwrap();
    let expected: String = (0..bodies.len()).map(|i| format!("{i} 7\n")).collect();
    prints(dir, ".", &expected);
}

/// A package `name` in `dir`: its `wj.toml` and its `src` folder.
fn package(dir: &Path, name: &str, dependencies: &str) {
    fs::create_dir_all(dir.join("src")).unwrap();
    let toml = format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\n{dependencies}");
    fs::write(dir.join("wj.toml"), toml).unwrap();
}

#[test]
fn a_receiver_whose_type_another_file_declares() {
    let tmp = tempfile::tempdir().unwrap();
    package(tmp.path(), "links", "");
    fs::write(tmp.path().join("src/shapes.wj"), SHAPES).unwrap();
    main_over_shapes_prints_seven(tmp.path());
}

#[test]
fn a_receiver_whose_type_another_package_declares() {
    let tmp = tempfile::tempdir().unwrap();
    let (lib, app) = (tmp.path().join("shapes"), tmp.path().join("app"));
    package(&lib, "shapes", "");
    fs::write(lib.join("src/lib.wj"), SHAPES).unwrap();
    package(
        &app,
        "app",
        "\n[dependencies]\nshapes = { path = \"../shapes\" }\n",
    );
    main_over_shapes_prints_seven(&app);
}

/// `len` of a program's own type is what that type declares. The receiver's type is only known through `pick`, and a
/// receiver of unknown type must not take the lists' `len`, whose result is an index.
#[test]
fn an_own_len_keeps_its_own_width() {
    let tmp = tempfile::tempdir().unwrap();
    let source = "struct Bag { items: Vec<int> }
impl Bag { fn len(self) -> int { 40 - 3_000_000_000 } }
fn pick<T: Clone>(xs: Vec<T>) -> T { xs[0].clone() }
fn main() {
    let b = pick([Bag { items: [1] }])
    let n = b.len()
    let m: int = n + 1
    println(\"${n} ${m}\")
}
";
    fs::write(tmp.path().join("p.wj"), source).unwrap();
    prints(tmp.path(), "p.wj", "-2999999960 -2999999959\n");
}

/// What the name alone used to say of a std method still holds, now by the receiver's type: a method call leaves an `int`
/// an `i64`, and a list whose elements are only read stays lent, as does a struct that holds a shared pointer.
#[test]
fn a_std_method_leaves_the_width_and_the_loan() {
    let source = "use std::sync::Arc
use std::sync::atomic::{AtomicI64, Ordering}
struct User { name: string, age: int }
struct Counter { count: Arc<AtomicI64> }
fn names(users: Vec<User>) -> Vec<string> {
    let mut out = Vec::new()
    for user in users { out.push(user.name.clone()) }
    out
}
fn value(c: Counter) -> int { c.count.load(Ordering::Relaxed) }
fn main() {
    let users = [User { name: \"a\", age: 1 }]
    let mut n = 3000000000
    n = n + 1
    println(\"${names(users).len()} ${users.len()} ${n.to_string()}\")
    for i in 0..2 { println(i.to_string()) }
    println(\"${value(Counter { count: Arc::new(AtomicI64::new(5)) })}\")
    let cs: Vec<char> = \"ab\".chars().collect()
    let times = cs.len() as int + 1
    println(cs[0].to_string().repeat(times))
}
";
    let tmp = tempfile::tempdir().unwrap();
    fs::write(tmp.path().join("p.wj"), source).unwrap();
    prints(tmp.path(), "p.wj", "1 1 3000000001\n0\n1\n5\naaa\n");
    let (ok, stdout, stderr) = wj(tmp.path(), &["build", "--no-cargo", "-o", "out", "p.wj"]);
    assert!(ok, "{stdout}{stderr}");
    let rust = fs::read_to_string(tmp.path().join("out/p.rs")).unwrap();
    for lent in ["users: &Vec<User>", "c: &Counter", "in 0_i64..2_i64"] {
        assert!(rust.contains(lent), "`{lent}` is not in\n{rust}");
    }
}
