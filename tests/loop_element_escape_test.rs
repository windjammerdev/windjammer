//! A part of a value the function only borrows (an element a loop hands out, a payload a `match` binds, an alias or a field of
//! either) that is returned or stored leaves that value, so it is copied there (CLONE-BORROWED-TO-OWNED, decided by
//! `ir::element_views`). The compiled build passed the reference on (`expected Item, found &Item`, WJ0003); the
//! interpreter ran the same programs.

#[path = "common/scratch.rs"]
mod scratch;
use scratch::Scratch;
use std::process::{Command, Stdio};

const WJ: &str = env!("CARGO_BIN_EXE_wj");

fn wj(dir: &std::path::Path, args: &[&str]) -> (bool, String) {
    let o = Command::new(WJ)
        .args(args)
        .current_dir(dir)
        .env("WJ_NO_STALE_WARN", "1")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let out = String::from_utf8_lossy(&o.stdout).into_owned();
    if o.status.success() {
        (true, out)
    } else {
        (
            false,
            format!("{out}{}", String::from_utf8_lossy(&o.stderr)),
        )
    }
}

/// Interpreted and compiled, `src` prints `want`.
fn both_print(name: &str, src: &str, want: &str) {
    let dir = Scratch::new(name);
    std::fs::write(dir.join("main.wj"), src).unwrap();
    for mode in ["--interpret", "--compiled"] {
        assert_eq!(
            wj(&dir, &["run", mode, "--no-lint", "main.wj"]),
            (true, want.to_string()),
            "{name} {mode}"
        );
    }
}

/// The Rust the compiler writes for `src`.
fn generated(name: &str, src: &str) -> String {
    let dir = Scratch::new(name);
    std::fs::write(dir.join("main.wj"), src).unwrap();
    let (ok, out) = wj(
        &dir,
        &["build", "main.wj", "--no-cargo", "--no-lint", "-o", "out"],
    );
    assert!(ok, "{out}");
    let main = ["out/main.rs", "out/src/main.rs"]
        .iter()
        .map(|p| dir.join(p))
        .find(|p| p.exists())
        .expect("a generated main.rs");
    std::fs::read_to_string(main).unwrap()
}

const FIND: &str = r#"struct Item {
    name: string,
    n: int,
}

struct Bag {
    items: Vec<Item>,
}

fn find(bag: Bag, n: int) -> Item {
    for item in bag.items {
        if item.n == n {
            return item
        }
    }
    Item { name: "none", n: 0 }
}
"#;

#[test]
fn an_element_of_a_borrowed_list_is_returned() {
    let main = "\nfn main() {\n    let bag = Bag { items: [Item { name: \"a\", n: 1 }, Item { name: \"b\", n: 2 }] }\n    println(find(bag, 2).n)\n}\n";
    both_print("escape-return", &format!("{FIND}{main}"), "2\n");
}

/// The copy is the caller's own: changing it changes nothing in the list, and the list is still the caller's.
#[test]
fn the_returned_element_is_independent_of_the_list() {
    let main = r#"
fn main() {
    let bag = Bag { items: [Item { name: "a", n: 1 }, Item { name: "b", n: 2 }] }
    let mut hit = find(bag, 2)
    hit.n = 9
    hit.name = "changed"
    println("${hit.n} ${bag.items[1].n} ${bag.items[1].name} ${bag.items.len()}")
}
"#;
    both_print("escape-independent", &format!("{FIND}{main}"), "9 2 b 2\n");
}

/// The parameter stays lent (a copy of one element, not of the list at every caller), and nothing is copied that need not be.
#[test]
fn only_the_escaping_element_is_copied() {
    let main = r#"
fn total(bag: Bag) -> int {
    let mut t = 0
    for item in bag.items {
        let alias = item
        t += alias.n
    }
    t
}

fn best(bag: Bag) -> int {
    let mut b = 0
    for item in bag.items {
        b = item.n
    }
    b
}

fn first_of_own() -> Item {
    let own = [Item { name: "a", n: 1 }]
    for item in own {
        return item
    }
    panic("empty")
}

fn main() {
    let bag = Bag { items: [Item { name: "a", n: 1 }] }
    println("${find(bag, 1).n} ${total(bag)} ${best(bag)} ${first_of_own().n}")
}
"#;
    let rust = generated("escape-emitted", &format!("{FIND}{main}"));
    assert!(
        rust.contains("fn find(bag: &Bag, n: i64) -> Item"),
        "{rust}"
    );
    assert!(rust.contains("return item.clone();"), "{rust}");
    assert_eq!(
        rust.matches(".clone()").count(),
        1,
        "one copy, at the return: {rust}"
    );
}

/// Every shape a loop hands an element out in, and every place that owns the value it is given.
const MARKS: &str = r#"use std::collections::HashMap

struct Mark { id: string, x: int }
struct Layer { marks: Vec<Mark> }
struct Outer { layers: Vec<Layer>, first: Layer }
struct Pair { left: Mark, right: Mark }

fn from_field(l: Layer, x: int) -> Mark {
    for m in l.marks { if m.x == x { return m } }
    panic("none")
}
fn from_path(o: Outer, x: int) -> Mark {
    for m in o.first.marks { if m.x == x { return m } }
    panic("none")
}
fn from_index(ls: Vec<Layer>, x: int) -> Mark {
    for m in ls[0].marks { if m.x == x { return m } }
    panic("none")
}
fn from_nested(o: Outer, x: int) -> Mark {
    for l in o.layers { for m in l.marks { if m.x == x { return m } } }
    panic("none")
}
fn field_of_element(o: Outer) -> Vec<Mark> {
    for l in o.layers { return l.marks }
    []
}
fn from_iter(l: Layer, x: int) -> Mark {
    for m in l.marks.iter() { if m.x == x { return m } }
    panic("none")
}
fn from_enumerate(l: Layer, at: int) -> Mark {
    for (i, m) in l.marks.iter().enumerate() { if i == at { return m } }
    panic("none")
}
fn from_skip(l: Layer) -> Mark {
    for m in l.marks.iter().skip(1) { return m }
    panic("none")
}
fn from_map(ms: HashMap<string, Mark>, key: string) -> Mark {
    for (k, m) in ms { if k == key { return m } }
    panic("none")
}
fn from_values(ms: HashMap<string, Mark>, x: int) -> Mark {
    for m in ms.values() { if m.x == x { return m } }
    panic("none")
}
fn largest(l: Layer) -> Mark {
    let mut best = l.marks[0]
    for m in l.marks { if m.x > best.x { best = m } }
    best
}
fn shifted(l: Layer) -> Pair {
    let mut p = Pair { left: Mark { id: "", x: 0 }, right: Mark { id: "", x: 0 } }
    for m in l.marks {
        p.left = p.right
        p.right = m
    }
    p
}
fn last_as_list(l: Layer) -> Vec<Mark> {
    let mut keep: Vec<Mark> = []
    for m in l.marks { keep = [m] }
    keep
}
fn into_slots(l: Layer) -> Vec<Mark> {
    let mut out = [Mark { id: "", x: 0 }, Mark { id: "", x: 0 }]
    let mut i = 0
    for m in l.marks {
        out[i] = m
        i += 1
    }
    out
}
fn from_live_local() -> int {
    let l = sample()
    let mut last = Mark { id: "", x: 0 }
    for m in l.marks { last = m }
    last.x + l.marks.len()
}
fn from_deep_local() -> Mark {
    let o = Outer { layers: [], first: sample() }
    let mut last = Mark { id: "", x: 0 }
    for m in o.first.marks { last = m }
    last
}
impl Layer {
    fn find(self, x: int) -> Mark {
        for m in self.marks { if m.x == x { return m } }
        panic("none")
    }
}
struct Picker { now: Mark, all: Vec<Mark> }
impl Picker {
    fn pick(self, id: string) -> bool {
        for m in self.all {
            if m.id == id {
                self.now = m
                return true
            }
        }
        false
    }
}
fn sample() -> Layer { Layer { marks: [Mark { id: "a", x: 4 }, Mark { id: "b", x: 5 }] } }

fn main() {
    let l = sample()
    let o = Outer { layers: [sample()], first: sample() }
    let mut ms: HashMap<string, Mark> = HashMap::new()
    ms.insert("k", Mark { id: "c", x: 6 })
    let mut picker = Picker { now: Mark { id: "", x: 0 }, all: sample().marks }
    println("${from_field(l, 5).id} ${from_path(o, 4).id} ${from_index([sample()], 5).id} ${from_nested(o, 5).id} ${field_of_element(o).len()}")
    println("${from_iter(l, 5).id} ${from_enumerate(l, 1).id} ${from_skip(l).id} ${from_map(ms, "k").id} ${from_values(ms, 6).id}")
    println("${largest(l).id} ${shifted(l).left.id}${shifted(l).right.id} ${last_as_list(l)[0].id} ${into_slots(l)[1].id} ${from_live_local()} ${from_deep_local().id}")
    println("${l.find(4).id} ${picker.pick("b")} ${picker.now.x} ${picker.all.len()} ${l.marks.len()} ${ms.len()}")
}
"#;

#[test]
fn an_element_escapes_every_kind_of_loop_into_every_owned_place() {
    both_print(
        "escape-loops",
        MARKS,
        "b a b b 2\nb b b c c\nb ab b b 7 b\na true 5 2 2 1\n",
    );
}

const PAYLOADS: &str = r#"struct Mark { id: string, x: int }
enum Shape { Bar(Mark), Pair(Mark, int), Named { mark: Mark }, Dot }
struct Layer { shapes: Vec<Shape>, one: Shape, opt: Option<Mark>, marks: Vec<Mark> }

fn bar(l: Layer) -> Mark {
    for s in l.shapes {
        match s {
            Shape::Bar(m) => { if m.x > 0 { return m } },
            _ => {},
        }
    }
    panic("none")
}
fn pair(l: Layer) -> Mark {
    for s in l.shapes {
        match s {
            Shape::Pair(m, n) => { if n > 0 { return m } },
            _ => {},
        }
    }
    panic("none")
}
fn named(l: Layer) -> Mark {
    for s in l.shapes {
        match s {
            Shape::Bar(m) => { if m.x < 0 { return m } },
            Shape::Named { mark } => { return mark },
            _ => {},
        }
    }
    panic("none")
}
fn from_option(l: Layer) -> Mark {
    match l.opt {
        Some(m) => { return m }
        None => { panic("none") }
    }
}
fn arm_block(l: Layer) -> Mark {
    match l.one {
        Shape::Bar(m) => { m }
        Shape::Pair(m, n) => m,
        _ => { panic("none") }
    }
}
fn arm_field(l: Layer) -> string {
    match l.opt {
        Some(m) => m.id,
        None => "none",
    }
}
fn alias(l: Layer) -> Mark {
    for m in l.marks {
        let k = m
        if k.x == 5 { return k }
    }
    panic("none")
}
fn own_copy(l: Layer) -> Mark {
    for m in l.marks {
        let mut k = m
        k.x += 1
        let kept: Mark = m
        if k.x == 6 && kept.x == 5 { return k }
    }
    panic("none")
}
fn branch(l: Layer, first: bool) -> Mark {
    for m in l.marks {
        let other = Mark { id: "other", x: 0 }
        let r = if first { m } else { other }
        return r
    }
    panic("none")
}
fn both_branches(l: Layer, first: bool) -> int {
    let mut t = 0
    for m in l.marks {
        for n in l.marks {
            let r = if first { m } else { n }
            t += r.x
        }
    }
    t
}
fn from_break(l: Layer) -> Mark {
    let r = loop {
        match l.opt {
            Some(m) => { break m }
            None => {}
        }
    }
    r
}
fn selected(l: Layer) -> Mark {
    match l.marks.max_by_key(|m| m.x) {
        Some(m) => m,
        None => panic("none"),
    }
}
fn selected_id(l: Layer) -> string {
    match l.marks.min_by_key(|m| m.x) {
        Some(m) => m.id,
        None => "none",
    }
}
fn held(l: Layer) -> Mark {
    let hit = l.marks.last()
    if let Some(m) = hit { return m }
    panic("none")
}
fn unwrapped(l: Layer) -> Mark {
    let k = l.marks.iter().last().unwrap()
    return k
}
fn sample() -> Layer {
    let k = Mark { id: "a", x: 4 }
    Layer { shapes: [Shape::Dot, Shape::Pair(k, 1), Shape::Named { mark: k }, Shape::Bar(k)], one: Shape::Bar(k), opt: Some(k), marks: [k, Mark { id: "b", x: 5 }] }
}

fn main() {
    let l = sample()
    println("${bar(l).id} ${pair(l).id} ${named(l).id} ${from_option(l).id} ${arm_block(l).id} ${arm_field(l)}")
    println("${alias(l).id} ${own_copy(l).x} ${branch(l, true).id} ${branch(l, false).id} ${both_branches(l, true)} ${from_break(l).id}")
    println("${selected(l).id} ${selected_id(l)} ${held(l).id} ${unwrapped(l).id} ${l.marks[1].x} ${l.shapes.len()}")
}
"#;

#[test]
fn a_matched_payload_and_an_alias_escape_like_the_element_they_name() {
    both_print(
        "escape-payloads",
        PAYLOADS,
        "a a a a a a\nb 6 a other 18 a\nb a b b 5 4\n",
    );
    let rust = generated("escape-payloads-emitted", PAYLOADS);
    assert!(!rust.contains(".clone().clone()"), "copied once: {rust}");
}

/// A payload the arm owns (the scrutinee was copied to free the map for the arm) is moved, not copied again.
#[test]
fn a_payload_the_arm_owns_is_not_copied_again() {
    let src = r#"use std::collections::HashMap
struct Entry { value: string, hits: int }
struct Cache { entries: HashMap<string, Entry> }
impl Cache {
    fn get(self, key: string) -> bool {
        match self.entries.get(key) {
            Some(e) => {
                self.entries.insert(key, Entry { value: e.value, hits: e.hits + 1 })
                true
            }
            None => false,
        }
    }
}
fn main() {
    let mut c = Cache { entries: HashMap::new() }
    c.entries.insert("k", Entry { value: "v", hits: 0 })
    println(c.get("k"))
}
"#;
    let rust = generated("escape-owned-arm", src);
    assert!(rust.contains("value: e.value, hits:"), "{rust}");
}
