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

//! A call links to what it names by declaration: a method by its receiver's type, a closure or a `fn(..)` parameter by its
//! binding, a free function by its declaration in scope. Two declarations that share a name never read each other's
//! signature. Each program must pass `wj check` and print the same text interpreted and compiled; the expected text is
//! written from the program's source.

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

fn program_prints(source: &str, expected: &str) {
    let tmp = tempfile::tempdir().unwrap();
    fs::write(tmp.path().join("p.wj"), source).unwrap();
    prints(tmp.path(), "p.wj", expected);
}

/// `d.items.remove(k)` is the list's method; the program's own `fn remove(d: Doc)` changes its argument, the method does not.
#[test]
fn std_method_beside_a_free_function() {
    program_prints(
        r#"struct Doc { items: Vec<int> }
fn remove(d: Doc) { d.items.push(0) }
fn drop_at(d: Doc, k: int) { d.items.remove(k) }
fn main() {
    let mut d = Doc { items: [1, 2] }
    let k = 0
    drop_at(d, k)
    remove(d)
    println("${d.items.len()} ${k}")
}
"#,
        r#"2 0
"#,
    );
}

/// `doc.data(node)` is `Document`'s method, which reads `node`; the free `fn data(t: Tokenizer)` changes its argument.
#[test]
fn user_method_beside_a_free_function() {
    program_prints(
        r#"struct Tokenizer { buf: string, state: int }
fn data(t: Tokenizer) { t.state = 5 }
struct Node { id: int }
struct Document { names: Vec<string> }
impl Document {
    fn data(self, node: Node) -> string { self.names[node.id].clone() }
}
fn show(doc: Document, node: Node) -> string { doc.data(node) }
fn main() {
    let doc = Document { names: ["a", "b"] }
    let node = Node { id: 1 }
    println("${show(doc, node)}")
    println("${doc.data(node)}")
    let mut t = Tokenizer { buf: "", state: 0 }
    data(t)
    println("${t.state} ${node.id}")
}
"#,
        r#"b
b
5 1
"#,
    );
}

/// Three functions named `push`: `Stack`'s method, the list's method, and a free one that changes its argument.
#[test]
fn user_type_with_the_std_method_and_the_free_function() {
    program_prints(
        r#"struct Stack { items: Vec<int>, pushes: int }
impl Stack {
    fn push(self, v: int) { self.pushes += 1; self.items.push(v) }
}
struct Bag { items: Vec<int> }
fn push(b: Bag) { b.items.push(9) }
fn put(s: Stack, v: int) { s.push(v) }
fn stash(b: Bag, v: int) { b.items.push(v) }
fn main() {
    let mut s = Stack { items: [], pushes: 0 }
    let mut b = Bag { items: [] }
    let v = 3
    put(s, v)
    stash(b, v)
    push(b)
    println("${s.pushes} ${s.items.len()} ${b.items.len()} ${v}")
}
"#,
        r#"1 1 2 3
"#,
    );
}

/// `D::fill` changes its argument, `E::fill` reads it. The receiver is a local whose `let` declares its type.
#[test]
fn two_types_with_one_method_name() {
    program_prints(
        r#"struct Doc { items: Vec<int> }
struct Node { id: int }
struct Holder { t: string, u: string }
struct E { k: int }
impl E {
    fn fill(self, d: Doc) -> int { d.items.len() + self.k }
}
struct D { k: int }
impl D {
    fn fill(self, n: Node) { n.id = self.k }
}
fn go(n: Node) {
    let d = D { k: 9 }
    d.fill(n)
}
fn main() {
    let mut n = Node { id: 3 }
    go(n)
    println("${n.id}")
    let e = E { k: 2 }
    let z = Doc { items: [5] }
    println("${e.fill(z)}")
}
"#,
        r#"9
3
"#,
    );
}

/// `let join = |a, b| ..` is the closure: `strings::join` takes a list and a borrowed text, the closure two texts.
#[test]
fn closure_named_like_a_std_function() {
    program_prints(
        r#"fn main() {
    let join = |a: string, b: string| "${a}-${b}"
    let x = "l"
    let y = "r"
    println("${join(x, y)} ${join("p", "q")}")
}
"#,
        r#"l-r p-q
"#,
    );
}

/// A `let` shadows the program's own `fn bump`, inside its scope only.
#[test]
fn closure_named_like_an_own_function() {
    program_prints(
        r#"struct C { n: int }
fn bump(c: C) { c.n += 1 }
fn run(c: C) -> int {
    let bump = |x: C| x.n * 10
    bump(c)
}
fn main() {
    let c = C { n: 4 }
    println("${run(c)}")
    let mut d = C { n: 1 }
    bump(d)
    println("${d.n} ${c.n}")
}
"#,
        r#"40
2 4
"#,
    );
}

/// A `fn(int) -> int` parameter shadows the program's own `fn apply`.
#[test]
fn parameter_named_like_an_own_function() {
    program_prints(
        r#"struct C { n: int }
fn apply(c: C) { c.n += 1 }
fn run(c: C, apply: fn(int) -> int) -> int { apply(c.n) }
fn main() {
    let c = C { n: 4 }
    println("${run(c, |x| x + 1)}")
    let mut d = C { n: 1 }
    apply(d)
    println("${d.n}")
}
"#,
        r#"5
2
"#,
    );
}

/// The condition calls the parameter, which returns a `bool`; the function of its name returns an `int`.
#[test]
fn parameter_returning_another_type_than_the_function() {
    program_prints(
        r#"struct C { n: int }
fn show(c: C) -> int { c.n }
fn run(c: C, show: fn(int) -> bool) -> int {
    let small = show(1)
    if show(c.n) { c.n } else if small { 1 } else { 0 }
}
fn main() {
    let c = C { n: 4 }
    println("${run(c, |x| x > 1)} ${show(c)}")
}
"#,
        r#"4 4
"#,
    );
}

/// A bare call in an impl names the free function, not the impl's method of that name.
#[test]
fn free_function_called_beside_a_sibling_method() {
    program_prints(
        r#"struct Buf { n: int }
fn fill(b: Buf) -> int { b.n * 2 }
struct Pool { buf: Buf, uses: int }
impl Pool {
    fn fill(self, b: Buf) -> int { b.n = 7; self.uses += 1; b.n }
    fn peek(self) -> int { fill(self.buf) }
}
fn main() {
    let mut p = Pool { buf: Buf { n: 3 }, uses: 0 }
    println("${p.peek()} ${p.buf.n}")
    let q = Pool { buf: Buf { n: 4 }, uses: 0 }
    println("${q.peek()}")
    let mut b = Buf { n: 1 }
    println("${p.fill(b)} ${b.n} ${p.uses}")
}
"#,
        r#"6 3
8
7 7 1
"#,
    );
}

/// The program's own `fn min` on floats is the function called.
#[test]
fn own_function_named_like_a_float_builtin() {
    program_prints(
        r#"fn min(a: float, b: float) -> float { a * 10.0 + b }
fn main() {
    let x = 1.5
    println("${min(x, 2.0)} ${min(3.0, 0.5)}")
}
"#,
        r#"17 30.5
"#,
    );
}

/// A std function named like a method of the program: `sqrt(x)` is `std::math::sqrt`, which changes nothing.
#[test]
fn std_function_beside_a_method_of_its_name() {
    program_prints(
        r#"use std::math::sqrt
struct E { k: float }
impl E { fn sqrt(self, v: float) { v = v + self.k } }
fn root(x: float) -> float { sqrt(x) }
fn main() {
    let x = 9.0
    println("${root(x)} ${x}")
    let mut y = 1.0
    E { k: 2.0 }.sqrt(y)
    println("${y}")
}
"#,
        "3 9\n3\n",
    );
}

/// A receiver whose type no declaration names here (a pattern binding, a tuple's part) picks none of the methods that share
/// the name: `Row::set` only reads its argument, `Grid::set` changes it.
#[test]
fn receiver_of_an_undeclared_type_picks_no_method() {
    program_prints(
        r#"struct Cell { v: int }
struct Grid { k: int }
impl Grid { fn set(self, c: Cell) { c.v = self.k } }
struct Row { k: int }
impl Row { fn set(self, c: Cell) -> int { c.v + self.k } }
struct Table { rows: Vec<Row> }
fn read(t: Table, c: Cell) -> int {
    match t.rows.get(0) { Some(r) => r.set(c), None => 0 }
}
fn read_part(c: Cell) -> int {
    let pair = (Row { k: 2 }, 3)
    pair.0.set(c)
}
fn main() {
    let c = Cell { v: 1 }
    println("${read_part(c)} ${c.v}")
    println("${read(Table { rows: [Row { k: 2 }] }, c)} ${c.v}")
}
"#,
        "3 1\n3 1\n",
    );
}

/// A package of `src/<name>.wj` files.
fn package(files: &[(&str, &str)]) -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(
        dir.join("wj.toml"),
        "[package]\nname = \"links\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    for (name, text) in files {
        fs::write(dir.join(format!("src/{name}.wj")), text).unwrap();
    }
    tmp
}

/// `Grid::set` changes its argument, `Row::set` reads it.
const SHAPES: &str = r#"pub struct Cell { pub v: int }
pub struct Grid { pub k: int }
impl Grid {
    pub fn new(k: int) -> Grid { Grid { k: k } }
    pub fn set(self, c: Cell) { c.v = self.k }
}
pub struct Row { pub k: int }
impl Row {
    pub fn set(self, c: Cell) -> int { c.v + self.k }
}
pub fn grid(k: int) -> Grid { Grid { k: k } }
pub fn row(k: int) -> Row { Row { k: k } }
"#;

/// The same across files: `Grid::set` changes its argument, `Row::set` and the free `set` of `util.wj` read it. The receivers
/// are a parameter, the result of an associated function and the result of a function of another file.
#[test]
fn methods_and_functions_of_other_files() {
    let main = r#"use shapes::{Cell, Grid, Row, grid}
use util

fn change(g: Grid, c: Cell) { g.set(c) }

fn change_by_constructor(c: Cell) {
    let g = Grid::new(6)
    g.set(c)
}

fn change_by_function(c: Cell) {
    let g = grid(7)
    g.set(c)
}

fn read(r: Row, c: Cell) -> int { r.set(c) + util::set(c) }

fn main() {
    let mut c = Cell { v: 1 }
    change(Grid { k: 5 }, c)
    print("${c.v} ")
    change_by_constructor(c)
    print("${c.v} ")
    change_by_function(c)
    println("${c.v}")
    let r = Row { k: 2 }
    println("${read(r, c)}")
    let d = Cell { v: 3 }
    println("${r.set(d)} ${util::set(d)} ${d.v}")
}
"#;
    let util = "use shapes::Cell

pub fn set(c: Cell) -> int { c.v * 2 }\n";
    let tmp = package(&[("shapes", SHAPES), ("util", util), ("main", main)]);
    prints(tmp.path(), ".", "5 6 7\n23\n5 6 3\n");
}

/// A receiver made by a function of another file has the type that function declares, wherever the call stands.
#[test]
fn receiver_made_by_a_function_of_another_file() {
    let main = r#"use shapes::{Cell, grid, row}
fn change(c: Cell) -> int {
    let g = grid(4)
    let pair = (g.set(c), c.v)
    pair.1
}
fn read(c: Cell) -> int {
    let r = row(4)
    let pair = (r.set(c), c.v)
    pair.0
}
fn main() {
    let mut a = Cell { v: 1 }
    println("${change(a)} ${a.v}")
    let b = Cell { v: 1 }
    println("${read(b)} ${b.v}")
}
"#;
    let tmp = package(&[("shapes", SHAPES), ("main", main)]);
    prints(tmp.path(), ".", "4 4\n5 1\n");
}

/// A parameter named like a module is a value: `shapes.set(c)` is `Row::set`, not the function `set` of `shapes.wj`.
#[test]
fn value_named_like_a_module() {
    let main = r#"use shapes::Cell
struct Row { k: int }
impl Row { fn set(self, c: Cell) -> int { c.v + self.k } }
fn read(shapes: Row, c: Cell) -> int { shapes.set(c) }
fn main() {
    let c = Cell { v: 1 }
    println("${read(Row { k: 2 }, c)} ${c.v}")
}
"#;
    let shapes = "pub struct Cell { pub v: int }\npub fn set(c: Cell) { c.v = 9 }\n";
    let tmp = package(&[("shapes", shapes), ("main", main)]);
    prints(tmp.path(), ".", "3 1\n");
}

/// The rule still fires where the linked method does change its argument, and only there.
#[test]
fn a_real_change_is_still_refused() {
    let main = r#"use shapes::{Cell, Grid, Row, grid}

fn change_named(g: Grid, c: Cell) { g.set(c) }

fn change_made(c: Cell) {
    let g = grid(4)
    g.set(c)
}

fn read(r: Row, c: Cell) -> int { r.set(c) }

fn main() {
    let a = Cell { v: 1 }
    let b = Cell { v: 1 }
    let c = Cell { v: 1 }
    let g = Grid::new(4)
    change_named(g, a)
    change_made(b)
    println("${read(Row { k: 1 }, c)} ${a.v} ${b.v}")
}
"#;
    let tmp = package(&[("shapes", SHAPES), ("main", main)]);
    let (ok, stdout, stderr) = wj(tmp.path(), &["check", "."]);
    let text = format!("{stdout}{stderr}");
    assert!(!ok, "a changed `let` without `mut` is accepted:\n{text}");
    let refused: Vec<&str> = text.lines().filter(|l| l.starts_with("error")).collect();
    let expected =
        ["a", "b"].map(|n| format!("error[WJ0051]: `{n}` is changed but is not declared `mut`"));
    assert_eq!(refused, expected, "{text}");
}

/// A `use` inside a function names the function it brings in, not a local value: the call still reads its declaration.
#[test]
fn function_named_by_a_use_in_the_body() {
    let main = r#"fn main() {
    use words::count
    use words::shout
    let words = ["a", "b"]
    println("${count(words)} ${shout("c")} ${words.len()}")
}
"#;
    let words = r#"pub fn count(words: Vec<string>) -> int { words.len() }
pub fn shout(word: string) -> string {
    let mut out = word
    out.push_str("!")
    out
}
"#;
    let tmp = package(&[("words", words), ("main", main)]);
    prints(tmp.path(), ".", "2 c! 2\n");
}

/// Every `.rs` text under `dir`.
fn generated_rust(dir: &Path) -> String {
    let entries = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path());
    entries
        .map(|path| match path.extension() {
            _ if path.is_dir() => generated_rust(&path),
            Some(ext) if ext == "rs" => fs::read_to_string(&path).unwrap(),
            _ => String::new(),
        })
        .collect()
}

/// Linked by declaration, calls keep what their callees say of the arguments: `strings.len(u.port)` only reads the field, so
/// `u` is lent; `self.reply(path, body)` takes both texts, so the public method accepts either kind of text for both.
#[test]
fn callers_are_lent_what_the_linked_callee_reads() {
    let lib = r#"use std::strings
pub struct Url { pub host: string, pub port: string }
pub fn origin(u: Url) -> string {
    let mut out = "${u.host}"
    if strings.len(u.port) > 0 { out = "${out}:${u.port}" }
    out
}
pub struct Reply { pub body: string }
pub struct App { pub names: Vec<string> }
impl App {
    pub fn handle(self, path: string, body: string) -> Reply { self.reply(path, body) }
    fn reply(self, path: string, body: string) -> Reply {
        let path = own(path)
        self.names.push(own(body))
        Reply { body: path }
    }
}
fn own(value: string) -> string { value }
"#;
    let tmp = package(&[("lib", lib)]);
    let (_, stdout, stderr) = wj(
        tmp.path(),
        &["build", "--no-cargo", "--no-lint", "-o", "out", "."],
    );
    let rust = generated_rust(&tmp.path().join("out"));
    for signature in [
        "pub fn origin(u: &Url) -> String",
        "pub fn handle(&mut self, path: impl Into<String>, body: impl Into<String>) -> Reply",
    ] {
        assert!(
            rust.contains(signature),
            "no `{signature}` in:\n{rust}\n{stdout}{stderr}"
        );
    }
}

/// The length of a value whose type is not known is a `usize`, as every builtin type declares it, whatever `len` the
/// program declares: the program compiles, and an index that runs up to such a length needs no casts.
#[test]
fn length_of_a_value_of_unknown_type() {
    let main = r#"struct Bag { items: Vec<int> }
impl Bag { fn len(self) -> int { self.items.len() as int } }
fn holds(prop: fn(Vec<int>) -> bool) -> bool { prop([1, 2]) }
fn must<T>(r: Result<T, string>) -> T {
    match r { Ok(v) => v, Err(e) => panic(e) }
}
fn split(n: int) -> Result<Vec<int>, string> { Ok([n, 2, 3]) }
fn main() {
    let xs = must(split(4))
    let mut i = 0
    let mut total = 0
    while i < xs.len() {
        total += xs[i]
        i += 1
    }
    println("${total} ${holds(|v| v.len() < 3)} ${Bag { items: [1] }.len()}")
}
"#;
    let tmp = package(&[("main", main)]);
    prints(tmp.path(), ".", "9 true 1\n");
    wj(
        tmp.path(),
        &["build", "--no-cargo", "--no-lint", "-o", "out", "."],
    );
    let rust = generated_rust(&tmp.path().join("out"));
    assert!(
        rust.contains("while i < xs.len()"),
        "the index is cast in:\n{rust}"
    );
}
