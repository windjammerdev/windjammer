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

//! How the Rust backend passes a call's arguments is decided by the function the call names, never by how that function
//! is spelled. Each program below declares a function, module or type with the name of a std one, is compiled and run,
//! and prints the same as when interpreted.

#[path = "common/scratch.rs"]
mod scratch;
use scratch::Scratch;
use std::process::Command;

const WJ: &str = env!("CARGO_BIN_EXE_wj");

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).replace("\r\n", "\n")
}

/// Writes `files` (the first is `main.wj`) and gives the folder with the generated `main.rs`.
fn build(name: &str, files: &[(&str, &str)]) -> (Scratch, String) {
    let dir = Scratch::new(&format!("declcallee-{name}"));
    for (file, src) in files {
        std::fs::write(dir.join(file), src).unwrap();
    }
    let build = Command::new(WJ)
        .args(["build", "--no-cargo", "--no-lint", "-o", "out", files[0].0])
        .current_dir(dir.path())
        .output()
        .unwrap();
    assert!(
        build.status.success(),
        "{name}: wj build: {}{}",
        text(&build.stdout),
        text(&build.stderr)
    );
    let rust = std::fs::read_to_string(dir.join("out").join("main.rs")).unwrap();
    (dir, rust)
}

/// The program prints `expected` both compiled and interpreted. Gives the generated `main.rs`.
fn agree(name: &str, files: &[(&str, &str)], expected: &str) -> String {
    let (dir, rust) = build(name, files);
    let bin = dir.join(format!("main_bin{}", std::env::consts::EXE_SUFFIX));
    let rustc = Command::new("rustc")
        .args(["--edition", "2021", "-A", "warnings", "-o"])
        .arg(&bin)
        .arg(dir.join("out").join("main.rs"))
        .output()
        .unwrap();
    assert!(
        rustc.status.success(),
        "{name}: rustc: {}\n{rust}",
        text(&rustc.stderr)
    );
    let compiled = Command::new(&bin).output().unwrap();
    assert_eq!(
        text(&compiled.stdout),
        expected,
        "{name}: compiled output {}",
        text(&compiled.stderr)
    );
    let interpreted = Command::new(WJ)
        .args(["run", "--interpret", "--no-lint", files[0].0])
        .current_dir(dir.path())
        .output()
        .unwrap();
    assert_eq!(
        text(&interpreted.stdout),
        expected,
        "{name}: interpreted output {}",
        text(&interpreted.stderr)
    );
    rust
}

/// `assert` is always available, and a program's own function of that name wins over it, wherever it is declared.
#[test]
fn a_program_function_named_assert_is_the_one_called() {
    let own = "pub fn assert(ok: bool) { println(\"own ${ok}\") }\n";
    let main = "fn main() {\n    assert(false)\n    assert(1 < 2)\n    println(\"end\")\n}\n";
    let expected = "own false\nown true\nend\n";
    agree("assert", &[("main.wj", &format!("{own}{main}"))], expected);
    for import in ["use crate::checks::assert", "use crate::checks::*"] {
        agree(
            "assert-imported",
            &[
                ("main.wj", &format!("mod checks\n{import}\n{main}")),
                ("checks.wj", own),
            ],
            expected,
        );
    }
    // its result and its other parameters are its own as well
    agree(
        "assert-value",
        &[(
            "main.wj",
            "fn assert(ok: bool, n: int) -> int { if ok { n * 2 } else { n } }\nfn main() { println(\"${assert(false, 5)} ${assert(true, 5)}\") }\n",
        )],
        "5 10\n",
    );
}

#[test]
fn the_std_assert_is_still_the_intrinsic() {
    let main =
        "fn main() {\n    assert(1 < 2)\n    assert(2 < 3, \"order\")\n    println(\"end\")\n}\n";
    let rust = agree("assert-std", &[("main.wj", main)], "end\n");
    assert!(rust.contains("assert!("), "{rust}");
    for import in ["use std::test::assert", "use std::test::*"] {
        let (_dir, rust) = build(
            "assert-std-import",
            &[("main.wj", &format!("{import}\n{main}"))],
        );
        assert!(rust.contains("assert!("), "{import}: {rust}");
    }
}

/// std's `Connection::query` takes `&str`; the program's own takes the `string` it declares, and a literal becomes one.
#[test]
fn a_literal_for_a_program_type_named_like_a_std_type_is_what_the_method_declares() {
    let store = r#"pub struct Connection { pub log: Vec<string> }
impl Connection {
    pub fn open() -> Connection { Connection { log: [] } }
    pub fn query(self, sql: string, args: Vec<string>) -> int {
        self.log.push(sql)
        for a in args { self.log.push(a) }
        self.log.len() as int
    }
    pub fn execute(self, sql: string) -> string {
        self.log.push(sql)
        "ran ${self.log.len()}"
    }
}
"#;
    let main = r#"mod store
use crate::store::Connection
fn main() {
    let mut c = Connection::open()
    println("${c.query("select", ["a", "b"])}")
    println(c.execute("drop"))
    println(c.log.join(","))
}
"#;
    let rust = agree(
        "connection",
        &[("main.wj", main), ("store.wj", store)],
        "3\nran 4\nselect,a,b,drop\n",
    );
    assert!(!rust.contains(".clone()"), "{rust}");
}

/// The same for a module of the program with the name of a std module.
#[test]
fn a_literal_for_a_program_module_named_like_a_std_module_is_what_the_function_declares() {
    agree(
        "strings",
        &[
            (
                "main.wj",
                "mod strings\nfn main() {\n    let b = strings::split(\"ab\", \"-\")\n    println(\"${b.len()} ${b[0]} ${b[1]}\")\n    println(strings::join(b, \"z\"))\n}\n",
            ),
            (
                "strings.wj",
                r#"pub fn split(text: string, delimiter: string) -> Vec<string> {
    let mut parts: Vec<string> = []
    parts.push(text)
    parts.push(delimiter)
    parts
}
pub fn join(parts: Vec<string>, sep: string) -> string {
    let mut all = parts
    all.push(sep)
    all.join("+")
}
"#,
            ),
        ],
        "2 ab -\nab+-+z\n",
    );
    agree(
        "fs",
        &[
            (
                "main.wj",
                "mod fs\nfn main() {\n    let e = fs::write(\"a/b\", \"text\")\n    println(\"${e.path} ${e.body}\")\n}\n",
            ),
            (
                "fs.wj",
                "pub struct Entry { pub path: string, pub body: string }\npub fn write(path: string, body: string) -> Entry { Entry { path: path, body: body } }\n",
            ),
        ],
        "a/b text\n",
    );
}

/// A parameter is `mut` only when the call changes it. `p.copy()` is a method of the program like `p.twin()`: the callee
/// changes the value it returns.
#[test]
fn a_program_method_named_copy_does_not_make_its_receiver_mutable() {
    let src = r#"struct Page { n: int, lines: Vec<int> }
impl Page {
    fn METHOD(self) -> Page { Page { n: self.n + 100, lines: self.lines } }
}
struct Desk { left: int }
impl Desk {
    fn use_up(self, p: Page) -> int { p.n = p.n + self.left; p.lines.push(p.n); p.n }
}
fn bump(p: Page) -> int {
    p.n = p.n + 1
    p.lines.push(p.n)
    p.n
}
fn by_function(p: Page) -> Page {
    let n = bump(p.METHOD())
    println("${n}")
    p
}
fn by_method(d: Desk, p: Page) -> Page {
    let n = d.use_up(p.METHOD())
    println("${n}")
    p
}
fn main() {
    let p = by_method(Desk { left: 5 }, by_function(Page { n: 1, lines: [] }))
    println("${p.n}")
}
"#;
    for method in ["twin", "copy"] {
        let rust = agree(
            method,
            &[("main.wj", &src.replace("METHOD", method))],
            "102\n106\n1\n",
        );
        assert!(!rust.contains("mut p: Page"), "{method}: {rust}");
    }
}

/// A function that gives a closure is emitted with `impl Fn` whatever its parameters are; an `extern fn` keeps the
/// pointer it declares.
#[test]
fn a_returned_function_type_is_a_closure() {
    let rust = agree(
        "closure",
        &[(
            "main.wj",
            "fn adder(n: int) -> fn(int) -> int { move |x| x + n }\nfn main() {\n    let f = adder(3)\n    println(\"${f(4)}\")\n}\n",
        )],
        "7\n",
    );
    assert!(rust.contains("-> impl Fn(i64) -> i64"), "{rust}");
    let (_dir, rust) = build(
        "extern-pointer",
        &[(
            "main.wj",
            "extern fn handler(n: int) -> fn(int) -> int\nfn main() { println(\"end\") }\n",
        )],
    );
    assert!(rust.contains("-> fn(i64) -> i64"), "{rust}");
}

/// The program starts at the `main` of its root file. A method or a function of an inline module with that name is an
/// ordinary function and does not install the program's capability grant.
#[test]
fn the_capability_grant_is_installed_where_the_program_starts() {
    let (dir, rust) = build(
        "grant",
        &[
            (
                "main.wj",
                r#"use std::fs
mod tool {
    pub fn main() -> int { 3 }
}
struct Menu { n: int }
impl Menu {
    fn main(self) -> int { self.n }
}
trait Page {
    fn main(self) -> int { 5 }
}
impl Page for int {}
fn load(name: string) -> string { fs::read_to_string("data/" + name).unwrap_or("none") }
fn main() {
    println("${tool::main()} ${Menu { n: 4 }.main()}")
    println(load("a.txt"))
}
"#,
            ),
            (
                "wj.toml",
                "[package]\nname = \"p\"\nversion = \"0.1.0\"\n\n[capabilities]\nfs.read = [\"./data/**\"]\n",
            ),
        ],
    );
    assert_eq!(rust.matches("caps::install(").count(), 1, "{rust}");
    let start = rust.rsplit("fn main() {").next().unwrap();
    assert!(
        start
            .trim_start()
            .starts_with("windjammer_runtime::caps::install("),
        "{rust}"
    );
    drop(dir);
}

/// An argument that compares two values is a `bool`: what it compares is read, not copied.
#[test]
fn a_comparison_given_to_a_function_copies_nothing() {
    let rust = agree(
        "comparison",
        &[(
            "main.wj",
            r#"struct Shelf { names: Vec<string>, first: string }
fn check(ok: bool, name: string) { println("${name} ${ok}") }
fn look(shelf: Shelf, wanted: string) {
    check(shelf.names[0] == "ab", "literal")
    check(shelf.names[1] != wanted, "parameter")
    check(shelf.names[0] < shelf.names[1] && shelf.first == shelf.names[0], "both")
}
fn main() {
    let shelf = Shelf { names: ["ab", "cd"], first: "ab" }
    look(shelf, "cd")
    check(shelf.names.len() == 2, "after")
}
"#,
        )],
        "literal true\nparameter false\nboth true\nafter true\n",
    );
    assert!(!rust.contains(".clone()"), "{rust}");
    let rust = agree(
        "comparison-of-a-call",
        &[(
            "main.wj",
            r#"fn check(ok: bool) { println("${ok}") }
fn keep(s: string, all: Vec<string>) -> Vec<string> {
    let mut more = all
    more.push(s)
    more
}
fn main() {
    let names = ["ab", "cd"]
    check(keep(names[0], names).len() == 3)
    println(names[0])
}
"#,
        )],
        "true\nab\n",
    );
    assert!(
        rust.contains(".clone()"),
        "a call inside the comparison still owns what it takes: {rust}"
    );
}
