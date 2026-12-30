//! A program's own `struct Map`, `struct Box` or `struct Signal` is a type like any other: its fields, methods and type
//! arguments mean what the program declares, whatever std or a UI package calls by that name. Which type a name means is
//! read from the declarations and imports in scope, so a module that imports std's type of the same name keeps std's.
//!
//! Before, the compiler went by the name: it wrote Rust's `HashMap` for the program's `Map`, a UI package's type for
//! `Signal`, and most of these programs did not compile (WJ0099).

use std::path::Path;
use std::process::{Command, Stdio};
use windjammer::stdlib_surface::std_types::StdType;

const WJ: &str = env!("CARGO_BIN_EXE_wj");

/// What `entry` prints with each engine.
fn printed(dir: &Path, entry: &str) -> [String; 2] {
    ["--interpret", "--compiled"].map(|engine| {
        let o = Command::new(WJ)
            .args(["run", engine, "--no-lint", entry])
            .current_dir(dir)
            .env("NO_COLOR", "1")
            .stdin(Stdio::null())
            .output()
            .unwrap();
        let (out, err) = (
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr),
        );
        assert!(
            o.status.success(),
            "{entry} {engine}: {:?}\n{out}{err}",
            o.status.code()
        );
        out.trim_end().to_string()
    })
}

fn files_print(files: &[(&str, &str)], entry: &str, expected: &str) {
    let tmp = tempfile::tempdir().unwrap();
    for (name, text) in files {
        let file = tmp.path().join(name);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }
    assert_eq!(
        printed(tmp.path(), entry),
        [expected, expected],
        "{files:?}"
    );
}

fn both_print(program: &str, expected: &str) {
    files_print(&[("main.wj", program)], "main.wj", expected);
}

/// A struct called `name`: made, changed, copied, compared, passed, and held by another struct.
const PLAIN: &str = r#"struct NAME {
    level: int,
    label: string,
}

impl NAME {
    fn new(level: int) -> NAME {
        NAME { level: level, label: "l${level}" }
    }
    fn raise(self, by: int) {
        self.level += by
    }
    fn show(self) -> string {
        "${self.label}:${self.level}"
    }
}

struct Panel {
    main: NAME,
    size: int,
}

fn level_of(p: Panel) -> int {
    p.main.level + p.size
}

fn higher(a: NAME, b: NAME) -> bool {
    a.level > b.level
}

fn main() {
    let mut a = NAME::new(3)
    a.raise(2)
    let b = NAME::new(4)
    println("${a.show()} ${b.show()} ${higher(a, b)} ${a == b}")
    let p = Panel { main: a, size: 10 }
    println("${level_of(p)} ${p.main.show()}")
}
"#;

const PLAIN_PRINTS: &str = "l3:5 l4:4 true false\n15 l3:5";

/// The same with one type argument, and methods called like those of std's collections.
const ONE_ARGUMENT: &str = r#"struct NAME<T> {
    item: T,
    uses: int,
}

impl<T> NAME<T> {
    fn put(self, item: T) {
        self.item = item
        self.uses += 1
    }
    fn count(self) -> int {
        self.uses
    }
}

struct Shelf {
    first: NAME<string>,
    size: int,
}

fn start(n: int) -> NAME<int> {
    NAME { item: n, uses: 0 }
}

fn double(b: NAME<int>) -> int {
    b.item * 2
}

fn main() {
    let mut b = start(4)
    b.put(5)
    println("${b.count()} ${double(b)}")
    let s = Shelf { first: NAME { item: "x", uses: 7 }, size: 1 }
    println("${s.first.item} ${s.first.count() + s.size}")
}
"#;

const ONE_ARGUMENT_PRINTS: &str = "1 10\nx 8";

/// The same with two.
const TWO_ARGUMENTS: &str = r#"struct NAME<K, V> {
    key: K,
    value: V,
    uses: int,
}

impl<K, V> NAME<K, V> {
    fn put(self, key: K, value: V) {
        self.key = key
        self.value = value
        self.uses += 1
    }
    fn count(self) -> int {
        self.uses
    }
}

struct Shelf {
    first: NAME<string, int>,
    size: int,
}

fn start(n: int) -> NAME<string, int> {
    NAME { key: "none", value: n, uses: 0 }
}

fn double(m: NAME<string, int>) -> int {
    m.value * 2
}

fn main() {
    let mut m = start(4)
    m.put("a", 5)
    println("${m.count()} ${double(m)} ${m.key}")
    let s = Shelf { first: m, size: 1 }
    println("${s.first.key} ${s.first.count() + s.size}")
}
"#;

const TWO_ARGUMENTS_PRINTS: &str = "1 10 a\na 2";

/// The program that declares a type with as many type arguments as std's `t` has.
fn generic_program(t: StdType) -> (&'static str, &'static str) {
    use StdType::*;
    match t {
        Map | OrderedMap | SlotMap | ConcurrentMap | HashMap | BTreeMap | Result => {
            (TWO_ARGUMENTS, TWO_ARGUMENTS_PRINTS)
        }
        OrderedSet | HashSet | BTreeSet | VecDeque | Vec | Box | Rc | Cow | Option | Ordering
        | Arc | Mutex | RwLock => (ONE_ARGUMENT, ONE_ARGUMENT_PRINTS),
    }
}

/// Every type of std, in four parts that run side by side.
fn a_quarter_of_stds_types(part: usize) {
    for &t in StdType::ALL.iter().skip(part).step_by(4) {
        both_print(&PLAIN.replace("NAME", t.name()), PLAIN_PRINTS);
        let (program, prints) = generic_program(t);
        both_print(&program.replace("NAME", t.name()), prints);
    }
}

#[test]
fn own_types_called_like_stds_1() {
    a_quarter_of_stds_types(0);
}

#[test]
fn own_types_called_like_stds_2() {
    a_quarter_of_stds_types(1);
}

#[test]
fn own_types_called_like_stds_3() {
    a_quarter_of_stds_types(2);
}

#[test]
fn own_types_called_like_stds_4() {
    a_quarter_of_stds_types(3);
}

/// A UI package declares its `Signal`; the compiler knows none.
#[test]
fn an_own_signal_is_not_a_ui_packages() {
    both_print(&PLAIN.replace("NAME", "Signal"), PLAIN_PRINTS);
    both_print(&ONE_ARGUMENT.replace("NAME", "Signal"), ONE_ARGUMENT_PRINTS);
}

/// `use` names std's type or the program's: only that line differs, and the value changes with it.
#[test]
fn the_import_decides_which_map_is_meant() {
    let shapes = r#"pub struct Map<K, V> {
    pub last: Option<V>,
    pub first: Option<K>,
}

impl<K, V> Map<K, V> {
    pub fn new() -> Map<K, V> {
        Map { last: None, first: None }
    }
    pub fn insert(self, k: K, v: V) {
        if self.first.is_none() {
            self.first = Some(k)
        }
        self.last = Some(v)
    }
    pub fn len(self) -> int {
        -1
    }
}
"#;
    let main = r#"IMPORT

mod shapes

struct Tally {
    counts: Map<string, int>,
}

fn tally(words: Vec<string>) -> Map<string, int> {
    let mut m = Map::new()
    for w in words {
        m.insert(w, 1)
    }
    m
}

fn size(m: Option<Map<string, int>>) -> int {
    match m {
        Some(x) => x.len() as int,
        None => 0,
    }
}

fn main() {
    let t = Tally { counts: tally(["a", "b", "a"]) }
    println("${t.counts.len()} ${size(Some(tally(["c"])))} ${size(None)}")
}
"#;
    for (import, prints) in [
        ("use std::map::Map", "2 1 0"),
        ("use crate::shapes::Map", "-1 -1 0"),
    ] {
        files_print(
            &[
                ("src/shapes.wj", shapes),
                ("src/main.wj", &main.replace("IMPORT", import)),
                (
                    "wj.toml",
                    "[package]\nname = \"tally\"\nversion = \"0.1.0\"\n",
                ),
            ],
            ".",
            prints,
        );
    }
}

const SHAPES: &str = r#"pub struct Map<K, V> {
    pub key: K,
    pub value: V,
}

impl<K, V> Map<K, V> {
    pub fn len(self) -> int {
        1
    }
}

pub struct Mutex<T> {
    pub item: T,
}

pub fn pair(k: string, v: int) -> Map<string, int> {
    Map { key: k, value: v }
}
"#;

const STATS: &str = r#"use std::map::Map
use std::sync::{Arc, Mutex}

pub struct Tally {
    pub counts: Map<string, int>,
}

pub struct Shared {
    pub hits: Arc<Mutex<int>>,
}

pub fn tally(words: Vec<string>) -> Map<string, int> {
    let mut m = Map::new()
    for w in words {
        m.insert(w, 1)
    }
    m
}

pub fn both(m: Option<Map<string, int>>) -> int {
    match m {
        Some(x) => x.len() as int,
        None => 0,
    }
}
"#;

const OWN: &str = r#"use crate::shapes::{Map, Mutex, pair}

pub struct Holder {
    pub inner: Map<string, int>,
    pub lock: Mutex<int>,
}

pub fn hold() -> Holder {
    Holder { inner: pair("k", 4), lock: Mutex { item: 9 } }
}
"#;

/// Neither `Map` is in scope here, and values of both are at hand.
const PLAIN_MODULE: &str = r#"use crate::own::hold
use crate::stats::tally

pub fn total() -> int {
    let h = hold()
    let inner = h.inner
    let t = tally(["a", "b"])
    let all = [t]
    inner.value + inner.len() + all.len() as int
}
"#;

const MAIN: &str = r#"use crate::own::hold
use crate::plain::total
use crate::stats::{tally, both, Tally}

mod inner {
    use std::map::OrderedMap

    pub fn one() -> OrderedMap<string, int> {
        let mut m = OrderedMap::new()
        m.insert("z", 26)
        m
    }
}

mod own_inner {
    pub struct SlotMap { pub n: int }
    pub fn slot() -> SlotMap { SlotMap { n: 3 } }
}

fn main() {
    let h = hold()
    println("${h.inner.key} ${h.inner.value} ${h.inner.len()} ${h.lock.item}")
    let t = tally(["a", "b", "a"])
    println("${both(Some(t.clone()))} ${Tally { counts: t }.counts.len()}")
    println("${total()} ${inner::one().len()} ${own_inner::slot().n}")
}
"#;

#[test]
fn each_module_of_a_package_means_the_type_in_its_scope() {
    files_print(
        &[
            ("src/shapes.wj", SHAPES),
            ("src/stats.wj", STATS),
            ("src/own.wj", OWN),
            ("src/plain.wj", PLAIN_MODULE),
            ("src/main.wj", MAIN),
            (
                "wj.toml",
                "[package]\nname = \"scopes\"\nversion = \"0.1.0\"\n",
            ),
        ],
        ".",
        "k 4 1 9\n2 2\n6 1 3",
    );
}

/// std's own maps, held, returned, passed and matched on: what the names meant before still holds.
#[test]
fn stds_maps_are_still_stds() {
    let program = r#"use std::map::NAME

struct Holder {
    items: NAME<string, int>,
}

fn build(n: int) -> NAME<string, int> {
    let mut m: NAME<string, int> = NAME::new()
    m.insert("a", n)
    m.insert("b", n + 1)
    m
}

fn at(m: Option<NAME<string, int>>, k: string) -> int {
    match m {
        Some(x) => x.get(k).copied().unwrap_or(0),
        None => -1,
    }
}

fn main() {
    let h = Holder { items: build(3) }
    println("${h.items.len()} ${at(Some(h.items), "b")} ${at(None, "b")}")
}
"#;
    for name in ["Map", "OrderedMap", "SlotMap", "ConcurrentMap"] {
        both_print(&program.replace("NAME", name), "2 4 -1");
    }
}

/// std's lock has no copy, so a struct that holds one gets none; the program's own has one, and the struct with it.
#[test]
fn an_own_lock_is_copied_like_any_value() {
    let program = r#"IMPORT

struct Desk {
    key: Mutex<int>,
    papers: Vec<int>,
}

OWN
fn main() {
    let a = Desk { key: MAKE, papers: [1, 2] }
    USE
}
"#;
    let own = program
        .replace("IMPORT\n", "")
        .replace("OWN", "struct Mutex<T> {\n    item: T,\n}\n")
        .replace("MAKE", "Mutex { item: 4 }")
        .replace(
            "USE",
            "let mut b = a.clone()\n    b.papers.push(3)\n    b.key.item = 5\n    \
             println(\"${a.key.item} ${a.papers.len()} ${b.key.item} ${b.papers.len()}\")",
        );
    both_print(&own, "4 2 5 3");
    let stds = program
        .replace("IMPORT", "use std::sync::Mutex")
        .replace("OWN\n", "")
        .replace("MAKE", "Mutex::new(4)")
        .replace("USE", "println(\"${a.papers.len()}\")");
    both_print(&stds, "2");
}

/// `Unit` is no type of the language: a struct of that name leaves the numbers beside it alone.
#[test]
fn a_struct_called_unit_changes_no_number() {
    let program = r#"struct NAME {
    size: i32,
}

fn take(n: i32) -> i32 {
    n + 1
}

fn make() -> NAME {
    let n = 7
    let more = take(n)
    NAME { size: more }
}

fn main() {
    println("${make().size}")
}
"#;
    for name in ["Unit", "Amount"] {
        both_print(&program.replace("NAME", name), "8");
    }
}

#[test]
fn a_text_that_lives_as_long_as_the_program() {
    let program = r#"const GREETING: &'static str = "hi"

fn name(n: int) -> &'static str {
    if n > 1 { "many" } else { "one" }
}

struct static_str {
    n: int,
}

impl static_str {
    fn make(n: int) -> static_str {
        Self { n: n }
    }
}

fn size(s: &static_str) -> int {
    s.n
}

fn main() {
    println("${GREETING} ${name(2)} ${size(static_str::make(3))}")
}
"#;
    both_print(program, "hi many 3");
}

/// std's `Box<impl Shape>` holds the value behind a pointer; the program's own `Box` holds it as it is.
#[test]
fn an_own_box_holds_the_value_itself() {
    let program = r#"trait Shape {
    fn area(&self) -> int
}

struct Square {
    side: int,
}

impl Shape for Square {
    fn area(self) -> int {
        self.side * self.side
    }
}

struct Box<T> {
    item: T,
    count: int,
}

fn total(b: Box<impl Shape>) -> int {
    b.item.area() * b.count
}

fn main() {
    println("${total(Box { item: Square { side: 3 }, count: 2 })}")
}
"#;
    both_print(program, "18");
}
