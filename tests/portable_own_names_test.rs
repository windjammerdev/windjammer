//! A program's own type or method with a std name is its own in JavaScript, TypeScript and Go output, as it is in the interpreter:
//! the portable lowering reads the declaration a name finds, never the name (`src/codegen/portable/alias.rs`, `lower/call.rs`,
//! `lower/lent.rs`). Each program runs on every one of them and prints the line written here.

#[path = "common/conformance/mod.rs"]
mod conformance;

#[path = "common/scratch.rs"]
mod scratch;
use conformance::backends::{compile_and_run, Backend, Outcome};
use scratch::Scratch;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

struct Program {
    name: &'static str,
    prints: &'static str,
    source: &'static str,
}

const PORTABLE: [Backend; 3] = [Backend::Js, Backend::Ts, Backend::Go];

fn wj() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_wj"))
}

/// What the program prints on `backend`, or why it does not run.
fn output(backend: Backend, name: &str, source: &str) -> String {
    let work = Scratch::new(&format!("own-names-{name}-{backend:?}"));
    match compile_and_run(&wj(), backend, work.path(), source) {
        Outcome::BuildFailed(why) => format!("does not build: {why}"),
        Outcome::Ran(_, exec) if exec.code != 0 => {
            format!("exits with {}: {}", exec.code, exec.stderr)
        }
        Outcome::Ran(_, exec) => exec.stdout.trim_end().to_string(),
    }
}

fn interpreted(name: &str, source: &str) -> String {
    let work = Scratch::new(&format!("own-names-{name}-interpreted"));
    let file = work.path().join("prog.wj");
    std::fs::write(&file, source).unwrap();
    let run = Command::new(wj())
        .args(["run", "--interpret"])
        .arg(&file)
        .current_dir(work.path())
        .output()
        .expect("wj runs");
    String::from_utf8_lossy(&run.stdout).trim_end().to_string()
        + if run.status.success() {
            ""
        } else {
            " (failed)"
        }
}

/// Every program prints its line on each backend and in the interpreter.
fn check(programs: &[Program]) {
    let next = AtomicUsize::new(0);
    let wrong: Mutex<Vec<String>> = Mutex::new(Vec::new());
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| {
                while let Some(p) = programs.get(next.fetch_add(1, Ordering::SeqCst)) {
                    let mut ran: Vec<(String, String)> = PORTABLE
                        .iter()
                        .map(|b| (format!("{b:?}"), output(*b, p.name, p.source)))
                        .collect();
                    ran.push(("interpreter".to_string(), interpreted(p.name, p.source)));
                    for (engine, got) in ran.into_iter().filter(|(_, got)| got != p.prints) {
                        wrong.lock().unwrap().push(format!(
                            "{} on {engine}: wanted `{}`, got `{got}`",
                            p.name, p.prints
                        ));
                    }
                }
            });
        }
    });
    let mut wrong = wrong.into_inner().unwrap();
    wrong.sort();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Types that the program declares under the name of a std type.
const OWN_TYPES: &[Program] = &[
    Program {
        name: "own_set",
        prints: "own:3",
        source: r#"struct Set<T> { items: Vec<T>, tag: string }
fn show(s: Set<int>) -> string { "${s.tag}:${s.items.len()}" }
fn main() {
    let s = Set { items: [1, 1, 2], tag: "own" }
    println(show(s))
}
"#,
    },
    Program {
        name: "own_map",
        prints: "200",
        source: r#"struct Map<K, V> {
    keys: Vec<K>,
    vals: Vec<V>,
}
impl<K, V> Map<K, V> {
    fn size(self) -> int { self.keys.len() }
}
fn describe(m: Map<int, string>) -> int { m.size() * 100 }
fn main() {
    let m: Map<int, string> = Map { keys: [1, 2], vals: ["a", "b"] }
    println("${describe(m)}")
}
"#,
    },
    Program {
        name: "own_hashmap",
        prints: "1-z",
        source: r#"struct HashMap<K, V> { first: K, second: V }
fn f(m: HashMap<int, string>) -> string { "${m.first}-${m.second}" }
fn main() { println(f(HashMap { first: 1, second: "z" })) }
"#,
    },
    Program {
        name: "own_vec",
        prints: "7",
        source: r#"struct Vec<T> { x: T, y: T }
fn f(v: Vec<int>) -> int { v.x + v.y }
fn main() { println("${f(Vec { x: 3, y: 4 })}") }
"#,
    },
    Program {
        name: "own_box",
        prints: "42",
        source: r#"struct Box<T> { value: T, width: int }
impl<T> Box<T> {
    fn area(self) -> int { self.width * 2 }
}
fn area_of(b: Box<string>) -> int { b.area() }
fn main() {
    let b = Box { value: "x", width: 21 }
    println("${area_of(b)}")
}
"#,
    },
    Program {
        name: "own_box_enum",
        prints: "42",
        source: r#"enum Box { Full(int), Empty }
impl Box {
    fn new(n: int) -> Box { if n > 0 { Box::Full(n + 1) } else { Box::Empty } }
    fn count(self) -> int { match self { Box::Full(n) => n, Box::Empty => 0 } }
}
fn main() {
    let b = Box::new(41)
    println("${b.count()}")
}
"#,
    },
    Program {
        name: "own_arc",
        prints: "7",
        source: r#"struct Arc<T> { from: T, to: T }
fn span(a: Arc<int>) -> int { a.to - a.from }
fn main() { println("${span(Arc { from: 3, to: 10 })}") }
"#,
    },
    Program {
        name: "own_result",
        prints: "5/6/e",
        source: r#"struct Result<T, E> { code: int, ok: T, err: E }
fn f(r: Result<int, string>) -> string { "${r.code}/${r.ok}/${r.err}" }
fn main() { println(f(Result { code: 5, ok: 6, err: "e" })) }
"#,
    },
    Program {
        name: "own_option",
        prints: "7 3",
        source: r#"enum Option<T> { Some(T), None, Maybe }
fn f(o: Option<int>) -> int { match o { Option::Some(n) => n, Option::None => 0, Option::Maybe => 7 } }
fn main() { println("${f(Option::Maybe)} ${f(Option::Some(3))}") }
"#,
    },
    Program {
        name: "own_ordering",
        prints: "2 -1",
        source: r#"enum Ordering { First, Last(int) }
fn place(o: Ordering) -> int { match o { Ordering::First => 0 - 1, Ordering::Last(n) => n } }
fn main() { println("${place(Ordering::Last(2))} ${place(Ordering::First)}") }
"#,
    },
    Program {
        name: "alias_set",
        prints: "3",
        source: r#"type Set<T> = Vec<T>
fn n(s: Set<int>) -> int { s.len() }
fn main() { println("${n([1, 1, 2])}") }
"#,
    },
];

/// Methods and functions that the program declares under the name of a std one, or that only a declaration can explain.
const OWN_CALLS: &[Program] = &[
    Program {
        name: "own_into",
        prints: "own-4",
        source: r#"struct Meters { n: int }
struct Label { text: string }
impl From<string> for Label {
    fn from(s: string) -> Label { Label { text: "from-${s}" } }
}
impl Meters {
    fn into(self) -> Label { Label { text: "own-${self.n}" } }
}
fn main() {
    let m = Meters { n: 4 }
    let l: Label = m.into()
    println(l.text)
}
"#,
    },
    Program {
        name: "own_collect",
        prints: "10 5 6 7 105",
        source: r#"struct Jar { n: int }
impl Jar {
    fn collect(self) -> int { self.n * 2 }
    fn first(self) -> int { self.n }
    fn parse(self) -> int { self.n + 1 }
    fn len(self) -> i32 { 7 }
    fn clone(self) -> Jar { Jar { n: self.n + 100 } }
}
fn main() {
    let j = Jar { n: 5 }
    println("${j.collect()} ${j.first()} ${j.parse()} ${j.len()} ${j.clone().n}")
}
"#,
    },
    Program {
        name: "own_entry",
        prints: "6",
        source: r#"struct Slot { v: int }
struct Book { n: int }
impl Book { fn entry(self, k: int) -> Slot { Slot { v: self.n + k } } }
impl Slot { fn or_insert(self, d: int) -> Slot { Slot { v: self.v + d } } }
fn main() {
    let b = Book { n: 1 }
    let mut v = 0
    v = b.entry(2).or_insert(3).v
    println("${v}")
}
"#,
    },
    Program {
        name: "own_scratch",
        prints: "3 9",
        source: r#"struct Scratch { generation: int }
impl Scratch {
    fn new_list(self) -> Vec<int> { [self.generation, 2, 3] }
}
fn main() {
    let s = Scratch { generation: 9 }
    let l = s.new_list()
    println("${l.len()} ${l[0]}")
}
"#,
    },
    Program {
        name: "own_arena",
        prints: "30",
        source: r#"struct Cell2 { v: int }
struct Arena<T> { items: Vec<T>, generation: int, id: int }
impl<T> Arena<T> {
    fn get_mut(self, i: int) -> T { self.items[self.id + i] }
}
fn main() {
    let a = Arena { items: [10, 20, 30], generation: 0, id: 1 }
    let x = a.get_mut(1)
    println("${x}")
}
"#,
    },
    Program {
        name: "own_arena_shape",
        prints: "30",
        source: r#"struct Arena<T> { items: Vec<T>, generation: int, id: int }
impl<T> Arena<T> {
    fn checked(self, i: int) -> int { 0 }
    fn get_mut(self, i: int) -> T { self.items[i] }
}
fn main() {
    let a = Arena { items: [10, 20, 30], generation: 0, id: 1 }
    println("${a.get_mut(2)}")
}
"#,
    },
    Program {
        name: "impl_into",
        prints: "m2",
        source: r#"struct Meters { n: int }
struct Label { text: string }
impl Into<Label> for Meters { fn into(self) -> Label { Label { text: "m${self.n}" } } }
fn main() { let l: Label = Meters { n: 2 }.into(); println(l.text) }
"#,
    },
    Program {
        name: "generic_ret",
        prints: "1 1",
        source: r#"struct S { n: int }
impl S { fn mk<T>(self) -> Vec<T> { Vec::new() } }
fn main() {
    let mut a: Vec<int> = S { n: 1 }.mk()
    a.push(3)
    let mut b: Vec<string> = S { n: 1 }.mk()
    b.push("x")
    println("${a.len()} ${b.len()}")
}
"#,
    },
];

/// The same names when they are std's.
const STD: &[Program] = &[
    Program {
        name: "box_std",
        prints: "3 5",
        source: r#"enum Tree { Leaf(int), Node(Box<Tree>, Box<Tree>) }
fn sum(t: Tree) -> int { match t { Tree::Leaf(n) => n, Tree::Node(a, b) => sum(*a) + sum(*b) } }
fn main() {
    let t = Tree::Node(Box::new(Tree::Leaf(1)), Box::new(Tree::Leaf(2)))
    let n: Box<u8> = Box::new(5)
    println("${sum(t)} ${n}")
}
"#,
    },
    Program {
        name: "entry",
        prints: "7",
        source: r#"use std::collections::HashMap
fn main() {
    let mut m: HashMap<string, int> = HashMap::new()
    *m.entry("a").or_insert(0) += 5
    *m.entry("a").or_insert(0) += 2
    println("${m["a"]}")
}
"#,
    },
];

/// A method declared `-> &mut T`: what it returns is the element, on both ways to use it.
const MUTABLE_RESULT: &str = r#"struct P { x: int }
struct Pool { items: Vec<P> }
impl Pool { fn slot(self, i: int) -> &mut P { &mut self.items[i] } }
fn main() {
    let mut p = Pool { items: [P { x: 1 }, P { x: 2 }] }
    let q = p.slot(1)
    q.x = 50
    p.slot(0).x = 40
    println("${p.items[0].x} ${p.items[1].x}")
}
"#;

#[test]
fn a_type_with_a_std_name_is_the_programs_own() {
    check(OWN_TYPES);
}

#[test]
fn a_method_with_a_std_name_is_the_programs_own() {
    check(OWN_CALLS);
}

#[test]
fn std_names_still_mean_std() {
    check(STD);
}

/// The compiled Rust program prints this line (rustc's own semantics of `&mut`). The interpreter prints `1 2` (it copies the
/// result), so it is not asked here.
#[test]
fn a_method_that_returns_a_mutable_reference_gives_the_place() {
    for backend in PORTABLE {
        assert_eq!(
            output(backend, "mutable_result", MUTABLE_RESULT),
            "40 50",
            "{backend:?}"
        );
    }
}

/// A method whose body does more than name the place has no portable form: refused, never copied.
#[test]
fn a_mutable_reference_from_a_longer_body_is_refused() {
    let source = MUTABLE_RESULT.replace(
        "{ &mut self.items[i] }",
        "{\n    let j = i\n    return &mut self.items[j]\n}",
    );
    assert_ne!(source, MUTABLE_RESULT);
    for backend in PORTABLE {
        let got = output(backend, "mutable_result_long", &source);
        assert!(
            got.contains("WJ0209")
                && got.contains("returns `&mut` and its body is more than the place it returns"),
            "{backend:?}: {got}"
        );
    }
}

/// `{:x}`, `{:X}`, `{:b}`, `{:o}`, `{:e}`: each is read as its own number form.
#[test]
fn every_number_form_prints_as_rust_prints_it() {
    let source = "fn main() {\n    let n = 255\n    let f = 1234.5\n    println(\"${n:x} ${n:X} ${n:b} ${n:o} ${n:#x} ${f:e}\")\n}\n";
    let expected = format!(
        "{:x} {:X} {:b} {:o} {:#x} {:e}",
        255, 255, 255, 255, 255, 1234.5
    );
    for backend in PORTABLE {
        assert_eq!(
            output(backend, "number_forms", source),
            expected,
            "{backend:?}"
        );
    }
}

/// A type name that nothing declares is refused, not taken for the std type it looks like.
#[test]
fn a_type_name_that_nothing_declares_is_refused() {
    for (name, source) in [
        (
            "Set",
            "fn n(s: Set<int>) -> int { s.len() }\nfn main() { println(\"${n([1, 1])}\") }\n",
        ),
        (
            "unit",
            "fn f() -> unit { println(\"u\") }\nfn main() { f() }\n",
        ),
        (
            "Nosuch",
            "struct S { x: Vec<Nosuch> }\nfn main() { println(\"x\") }\n",
        ),
    ] {
        for backend in PORTABLE {
            let got = output(backend, &format!("undeclared-{name}"), source);
            assert!(
                got.contains("WJ0209")
                    && got.contains(&format!("the type `{name}`, which nothing declares")),
                "{name} on {backend:?}: {got}"
            );
        }
    }
}
