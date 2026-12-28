//! The Rust backend classifies by declaration, never by a name. A program that declares a name the compiler also knows,
//! or that calls a field anything at all, prints the same in the interpreter and compiled.

use std::path::Path;
use std::process::Command;

const WJ: &str = env!("CARGO_BIN_EXE_wj");

fn run(file: &Path, engine: &str) -> String {
    let o = Command::new(WJ)
        .args(["run", engine])
        .arg(file)
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert!(
        o.status.success(),
        "{engine} failed:\n{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    );
    String::from_utf8_lossy(&o.stdout).to_string()
}

/// The program prints `want` interpreted and compiled.
fn both_print(source: &str, want: &str) {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("main.wj");
    std::fs::write(&file, source).unwrap();
    assert_eq!(run(&file, "--interpret"), want, "interpreted");
    assert_eq!(run(&file, "--compiled"), want, "compiled");
}

/// The Rust source the program is lowered to.
fn emitted(source: &str) -> String {
    let tmp = tempfile::tempdir().unwrap();
    let (file, out) = (tmp.path().join("main.wj"), tmp.path().join("out"));
    std::fs::write(&file, source).unwrap();
    let o = Command::new(WJ)
        .args(["build", "--no-cargo"])
        .arg(&file)
        .arg("-o")
        .arg(&out)
        .output()
        .unwrap();
    assert!(
        o.status.success(),
        "build failed:\n{}",
        String::from_utf8_lossy(&o.stderr)
    );
    std::fs::read_to_string(out.join("main.rs")).unwrap()
}

// ---- T: Clone comes from the types that are copied, not from the field names `data` and `dense` ----

/// A getter over `FIELD: T` and over `FIELD: Vec<T>`; only the names `data` and `dense` used to compile.
fn getters_with_field(field: &str) -> String {
    r#"
struct One<T> { FIELD: T }
impl One<T> {
    pub fn get(self) -> T { self.FIELD }
}
struct Many<T> { FIELD: Vec<T> }
impl Many<T> {
    pub fn at(self, i: int) -> T { self.FIELD[i] }
    pub fn all(self) -> Vec<T> { self.FIELD }
}
fn main() {
    let one = One { FIELD: "x" }
    println("${one.get()}${one.get()}")
    let many = Many { FIELD: ["a", "b"] }
    println("${many.at(1)} ${many.all().len()}")
}
"#
    .replace("FIELD", field)
}

#[test]
fn a_generic_getter_compiles_whatever_its_field_is_called() {
    for field in ["value", "items", "data", "dense"] {
        both_print(&getters_with_field(field), "xx\nb 2\n");
    }
}

#[test]
fn every_copied_type_parameter_is_bound_not_only_a_single_one() {
    both_print(
        r#"
struct Pair<K, V> { left: Vec<K>, right: V }
impl Pair<K, V> {
    pub fn key(self, i: int) -> K { self.left[i] }
    pub fn both(self) -> (K, V) { (self.left[0], self.right) }
}
fn main() {
    let p = Pair { left: ["a", "b"], right: 3 }
    let b = p.both()
    println("${p.key(1)} ${b.0} ${b.1}")
}
"#,
        "b a 3\n",
    );
}

#[test]
fn a_copy_through_a_local_a_match_a_sibling_and_a_std_view_is_found() {
    both_print(
        r#"
struct Stack<T> { rows: Vec<T>, top: Option<T>, spare: T }
impl Stack<T> {
    pub fn swap(self, v: T) -> T {
        let old = self.spare
        self.spare = v
        old
    }
    pub fn top_or(self, d: T) -> T {
        match self.top { Some(v) => v, None => d }
    }
    pub fn top_or_spare(self) -> T { self.top_or(self.spare) }
    pub fn peek(self) -> Option<T> { self.rows.first() }
    pub fn all(self) -> Vec<T> {
        let mut out = self.rows
        out.push(self.spare)
        out
    }
}
fn main() {
    let mut s = Stack { rows: ["a"], top: None, spare: "b" }
    println(s.swap("c"))
    println("${s.top_or("d")} ${s.top_or_spare()} ${s.all().len()}")
    println(s.peek().unwrap_or("none"))
}
"#,
        "b\nd c 2\na\n",
    );
}

#[test]
fn a_trait_impl_states_the_bound_its_method_needs() {
    both_print(
        r#"
trait Source<T> { fn fetch(&self) -> T }
struct Cup<T> { data: T }
impl<T> Source<T> for Cup<T> { fn fetch(self) -> T { self.data } }
fn main() {
    let c = Cup { data: "q" }
    println(c.fetch())
}
"#,
        "q\n",
    );
}

#[test]
fn a_copy_written_in_the_program_needs_the_bound_whoever_owns_the_value() {
    both_print(
        r#"
struct Letter<T> { id: int, body: T }
struct Copied<T> { id: int, body: T }
impl<T> Copied<T> {
    pub fn from(letter: Letter<T>) -> Copied<T> {
        let kept = letter.body.clone()
        Copied { id: letter.id, body: kept }
    }
}
fn main() {
    let c = Copied::from(Letter { id: 1, body: "hi" })
    println("${c.id} ${c.body}")
}
"#,
        "1 hi\n",
    );
}

/// `Task` holds a closure, so it is not `Clone`; no method below copies a `T`.
#[test]
fn a_method_that_copies_no_type_parameter_asks_for_no_clone() {
    both_print(
        r#"
use std::sync::Arc
struct Task { run: fn(int) -> int }
struct Slot<T> { data: Arc<T>, dense: Vec<T>, n: int }
impl Slot<T> {
    pub fn size(self) -> int { self.dense.len() + self.n }
    pub fn handle(self) -> Arc<T> { self.data }
    pub fn add(self, v: T) { self.dense.push(v) }
    pub fn last(self) -> Option<T> { self.dense.pop() }
}
fn main() {
    let mut s = Slot { data: Arc::new(Task { run: |x| x + 1 }), dense: [], n: 2 }
    s.add(Task { run: |x| x + 2 })
    let h = s.handle()
    println("${s.size()}")
    println("${s.last().is_some()} ${s.size()}")
}
"#,
        "3\ntrue 2\n",
    );
}

// ---- a call of the program's own function or method is that call ----

#[test]
fn an_own_function_format_gives_what_it_declares_in_a_match_and_an_if() {
    both_print(
        r#"
struct Money { cents: int }
fn format(m: Money) -> Money { Money { cents: m.cents + 1 } }
fn main() {
    let n = 2
    let m = match n { 2 => format(Money { cents: 4 }), _ => Money { cents: 0 } }
    println("${m.cents}")
    let k = if n > 1 { format(Money { cents: 9 }) } else { Money { cents: 0 } }
    println("${k.cents}")
}
"#,
        "5\n10\n",
    );
}

#[test]
fn the_built_in_format_is_still_text_beside_text_and_in_an_arm() {
    both_print(
        r#"
fn tag(x: int) -> string { format("<{}>", x) }
fn main() {
    let n = 3
    let who = "z"
    println(format("{}", n) + who)
    let r = match n { 1 => "one", _ => format("many {}", n) }
    let b = if n > 2 { format("big {}", n) } else { "small" }
    println("${r} ${b} ${tag(4)}")
}
"#,
        "3z\nmany 3 big 3 <4>\n",
    );
}

#[test]
fn a_closure_named_like_a_built_in_is_what_the_call_calls() {
    both_print(
        r#"
fn apply(format: fn(int) -> int) -> int { format(3) }
fn main() {
    let todo = |x| x + 1
    let vec = |x: int| x * 2
    let unimplemented = |x: int| x - 1
    println("${todo(3)} ${vec(4)} ${unimplemented(2)} ${apply(|x| x + 5)}")
    let println = |x: int| x * 3
    let assert_eq = |x: int, y: int| x + y
    let assert = |x: int| x + 10
    let y = println(2)
    print("${y} ${assert_eq(1, 2)} ${assert(1)}")
}
"#,
        "4 8 1 8\n6 3 11",
    );
}

#[test]
fn an_own_method_collect_does_not_type_the_iterator_in_its_argument() {
    both_print(
        r#"
struct Bag { n: int }
impl Bag {
    pub fn collect(self, xs: Vec<int>) -> string { "${self.n}:${xs.len()}" }
}
fn main() {
    let xs = [1, 2, 3]
    let bag = Bag { n: 7 }
    let s: string = bag.collect(xs.map(|x| x * 2).collect())
    println(s)
}
"#,
        "7:3\n",
    );
}

#[test]
fn std_collect_and_map_views_keep_their_declared_items() {
    both_print(
        r#"
use std::collections::BTreeMap
fn main() {
    let s: string = "abc".chars().rev().collect()
    let mut h: HashMap<string, int> = HashMap::new()
    h.insert("k", 1)
    let mut b: BTreeMap<string, int> = BTreeMap::new()
    b.insert("x", 5)
    b.insert("y", 6)
    let ks: Vec<string> = h.keys().collect()
    let bs: Vec<string> = b.keys().collect()
    let vs: Vec<int> = b.values().collect()
    println("${s} ${ks[0]} ${bs[1]} ${vs[0] + vs[1]}")
}
"#,
        "cba k y 11\n",
    );
}

#[test]
fn an_own_box_gets_no_std_box_around_a_field_value() {
    let source = r#"
struct Box<T> { value: T }
struct Holder { b: Box<int> }
fn make(n: int) -> Box<int> { Box { value: n } }
fn main() {
    let h = Holder { b: make(4) }
    println("${h.b.value}")
}
"#;
    let rust = emitted(source);
    assert!(
        !rust.contains("Box::new("),
        "the program's `Box` has no `new`:\n{rust}"
    );
}
