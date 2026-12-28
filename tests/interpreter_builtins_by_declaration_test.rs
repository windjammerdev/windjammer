//! What the interpreter's builtins do with a value goes by the declaration of its type, not by the type's spelling: a
//! program's own `enum Option` is no std option, its own `struct RoadMap<T>` is no map, its own `trait Ord` does not
//! order anything. Compared with the compiled program wherever it builds.

use std::path::Path;
use std::process::Command;

fn run_in(dir: &Path, flags: &[&str], src: &str) -> (Option<i32>, String, String) {
    let file = dir.join("main.wj");
    std::fs::write(&file, src).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_wj"))
        .arg("run")
        .args(flags)
        .arg(&file)
        .current_dir(dir)
        .output()
        .unwrap();
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    (out.status.code(), text(&out.stdout), text(&out.stderr))
}

const INTERPRETED: [&[&str]; 3] = [
    &["--interpret"],
    &["--interpret", "--no-jit"],
    &["--interpret", "--engine", "walker"],
];

fn assert_prints(modes: &[&[&str]], src: &str, want: &str) {
    for flags in modes {
        let dir = tempfile::TempDir::new().unwrap();
        let (code, out, err) = run_in(dir.path(), flags, src);
        assert_eq!(
            (code, out.as_str()),
            (Some(0), want),
            "{flags:?}: {err}\n{src}"
        );
    }
}

fn assert_all_engines_print(src: &str, want: &str) {
    assert_prints(&INTERPRETED, src, want);
    assert_prints(&[&["--compiled"]], src, want);
}

#[test]
fn an_own_option_has_its_own_methods() {
    let src = r#"@derive(Debug, Clone, PartialEq)
enum Option { Nothing, Just(int) }

impl Option {
    fn is_some(self) -> string { "own" }
    fn unwrap(self) -> int { 99 }
    fn unwrap_or(self, d: int) -> int { 98 + d }
}

fn main() {
    let o = Option::Just(4)
    println("${o.is_some()} ${o.unwrap()} ${o.unwrap_or(1)} ${o:?}")
}
"#;
    assert_all_engines_print(src, "own 99 99 Just(4)\n");
}

#[test]
fn an_own_ordering_has_its_own_methods() {
    let src = r#"@derive(Debug, Clone, PartialEq)
enum Ordering { First, Second, Third, Fourth }

impl Ordering {
    fn reverse(self) -> int { 42 }
    fn is_lt(self) -> string { "own" }
}

fn main() {
    let o = Ordering::Fourth
    println("${o.reverse()} ${o.is_lt()} ${o:?}")
}
"#;
    assert_all_engines_print(src, "42 own Fourth\n");
}

#[test]
fn an_own_result_has_its_own_methods() {
    let src = r#"@derive(Debug, Clone, PartialEq)
enum Result { Lost(int), Won(int) }

impl Result {
    fn is_ok(self) -> bool { false }
    fn map(self, by: int) -> int { match self { Result::Lost(n) => 0 - n * by, Result::Won(n) => n * by } }
}

fn main() {
    let r = Result::Lost(4)
    println("${r.is_ok()} ${r.map(3)} ${r:?}")
}
"#;
    assert_all_engines_print(src, "false -12 Lost(4)\n");
}

/// One call, reached by a std value and by a value of the program's enum of the same name.
#[test]
fn std_values_beside_an_own_option_stay_std() {
    let src = r#"@derive(Debug, Clone, PartialEq)
enum Option { Nothing, Just(int) }

impl Option {
    fn is_some(self) -> bool { false }
}

fn main() {
    let xs = [3, 1, 2]
    let mut i = 0
    while i < 3 {
        println("${xs.first().is_some()} ${Option::Just(i).is_some()}")
        i = i + 1
    }
    println("${xs.first() ?? 0}")
}
"#;
    assert_prints(&INTERPRETED, src, "true false\ntrue false\ntrue false\n3\n");
    // and through one call of a generic function
    let src = r#"@derive(Debug, PartialEq)
enum Option { Nothing, Just(int) }

impl Clone for Option {
    fn clone(self) -> Option { Option::Nothing }
}

fn twin<T: Clone>(x: T) -> T { x.clone() }

fn main() {
    let mut xs = [3, 1, 2]
    println("${twin(xs.pop()):?} ${twin(Option::Just(1)):?} ${twin(xs.pop()):?}")
}
"#;
    assert_all_engines_print(src, "Some(2) Nothing Some(1)\n");
    // and through one call that the engine compiles once for both
    let src = r#"enum Option { Nothing, Just(int) }

impl Clone for Option {
    fn clone(self) -> Option {
        println("own")
        Option::Nothing
    }
}

fn copy_of(x: impl Clone) {
    let y = x.clone()
    println("copied")
}

fn main() {
    let mut xs = [3, 1, 2]
    copy_of(xs.pop())
    copy_of(Option::Just(1))
}
"#;
    assert_all_engines_print(src, "copied\nown\ncopied\n");
}

#[test]
fn an_own_option_is_written_to_json_as_any_enum() {
    let src = r#"use std::json

@derive(Debug, Clone)
enum Option { Nothing, Just(int) }

@derive(Debug, Clone)
struct S { o: Option }

fn main() {
    for s in [S { o: Option::Just(4) }, S { o: Option::Nothing }] {
        match json.to_string(s) { Ok(t) => println("${t}"), Err(e) => println("err ${e}") }
    }
}
"#;
    assert_all_engines_print(src, "{\"o\":{\"Just\":4}}\n{\"o\":\"Nothing\"}\n");
}

#[test]
fn json_is_read_into_the_type_a_name_means() {
    // an own type whose name ends in `Map` is a struct
    let own = r#"use std::json

@derive(Debug, Clone)
struct RoadMap<T> { name: string, stops: Vec<T> }

@derive(Debug, Clone)
struct VecDeque { a: int }

@derive(Debug, Clone)
struct S { v: VecDeque }

fn main() {
    match json.parse_string::<RoadMap<int>>("{\"name\":\"x\",\"stops\":[]}") {
        Ok(m) => println("${m.name} ${m.stops.len()}"),
        Err(e) => println("err ${e}"),
    }
    match json.parse_string::<S>("{\"v\":{\"a\":1}}") {
        Ok(s) => println("${s.v.a}"),
        Err(e) => println("err ${e}"),
    }
}
"#;
    assert_all_engines_print(own, "x 0\n1\n");
    // every collection of std that starts empty, an alias of one, and `char`
    let std = r#"use std::json
use std::collections::HashMap
use std::collections::BTreeMap
use std::collections::HashSet
use std::collections::BTreeSet
use std::collections::VecDeque

type Scores = HashMap<string, int>

@derive(Debug, Clone)
struct S { a: HashSet<int>, b: BTreeSet<string>, q: VecDeque<int>, s: Scores, m: BTreeMap<string, char> }

fn main() {
    match json.parse_string::<S>("{\"a\":[1,2,2],\"b\":[\"y\",\"x\"],\"q\":[1,2,2],\"s\":{\"x\":3},\"m\":{\"k\":\"c\"}}") {
        Ok(v) => println("${v.a.len()} ${v.b:?} ${v.q.len()} ${v.s:?} ${v.m:?}"),
        Err(e) => println("err ${e}"),
    }
}
"#;
    assert_all_engines_print(std, "2 {\"x\", \"y\"} 3 {\"x\": 3} {\"k\": 'c'}\n");
    // the maps of `std/map.wj`
    let maps = r#"use std::json

type Scores = Map<string, int>

@derive(Debug, Clone)
struct S { a: Map<string, int>, b: SlotMap<string, int>, c: ConcurrentMap<string, int>, d: Scores }

fn main() {
    match json.parse_string::<S>("{\"a\":{\"x\":1},\"b\":{\"x\":2},\"c\":{\"x\":3},\"d\":{\"x\":4}}") {
        Ok(v) => println("${v.a:?} ${v.b:?} ${v.c:?} ${v.d:?}"),
        Err(e) => println("err ${e}"),
    }
}
"#;
    assert_all_engines_print(maps, "{\"x\": 1} {\"x\": 2} {\"x\": 3} {\"x\": 4}\n");
    // they can be made too (the compiled build of a program that imports one does not build)
    let made = r#"use std::map::Map
use std::map::SlotMap

fn main() {
    let mut m: Map<string, int> = Map::new()
    m.insert("x", 1)
    let mut s: SlotMap<string, int> = SlotMap::new()
    s.insert("y", 2)
    println("${m:?} ${s:?} ${m.len() + s.len()}")
}
"#;
    assert_prints(&INTERPRETED, made, "{\"x\": 1} {\"y\": 2} 2\n");
}

/// `OrderedMap` is a host object with an `insert`: it keeps the order of the text. (The compiled build of a program that
/// imports it does not build.)
#[test]
fn json_fills_an_ordered_map_in_the_order_of_the_text() {
    let src = r#"use std::json
use std::map::OrderedMap

fn main() {
    let read: Result<OrderedMap<string, int>, string> = json.parse_string("{\"b\":2,\"a\":1}")
    match read {
        Ok(m) => println("${m:?}"),
        Err(e) => println("err ${e}"),
    }
}
"#;
    assert_prints(&INTERPRETED, src, "{\"b\": 2, \"a\": 1}\n");
}

#[test]
fn an_enum_that_derives_ord_is_ordered() {
    let src = r#"@derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)
enum Level { Low, High }

fn main() {
    println("${Level::High.max(Level::Low):?} ${Some(Level::High).min(Some(Level::Low)):?}")
    println("${Level::Low.cmp(Level::High):?}")
}
"#;
    assert_all_engines_print(src, "High Some(Low)\nLess\n");
}

#[test]
fn a_trait_the_program_calls_ord_orders_nothing() {
    // it is in another module: the derive still means std's
    let elsewhere = r#"mod a {
    pub trait Ord { fn cmp(self, other: int) -> string }
}

@derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)
struct V { x: int }

fn main() {
    println("${V { x: 1 }.max(V { x: 2 }):?}")
}
"#;
    assert_all_engines_print(elsewhere, "V { x: 2 }\n");
    // it comes in with a `*` import
    let glob = r#"mod a {
    pub trait Ord { fn cmp(self, other: int) -> string }
}

use a::*

@derive(Debug, Clone)
struct S { a: int }

impl Ord for S {
    fn cmp(self, other: int) -> string { "own ${other}" }
}

fn main() {
    println("${S { a: 1 }.cmp(3)}")
    println("${Some(S { a: 1 }).max(Some(S { a: 2 })):?}")
}
"#;
    // it is the one in scope: a container of the type has no order (trunk called the own `cmp`)
    let own = r#"trait Ord { fn cmp(self, other: int) -> string }

@derive(Debug, Clone)
struct S { a: int }

impl Ord for S {
    fn cmp(self, other: int) -> string { "own ${other}" }
}

fn main() {
    println("${S { a: 1 }.cmp(3)}")
    let m = Some(S { a: 1 }).max(Some(S { a: 2 }))
    println("${m:?}")
}
"#;
    for src in [own, glob] {
        for flags in INTERPRETED {
            let dir = tempfile::TempDir::new().unwrap();
            let (code, out, err) = run_in(dir.path(), flags, src);
            assert_eq!(
                (code, out.as_str()),
                (Some(1), "own 3\n"),
                "{flags:?}: {err}\n{src}"
            );
            assert!(
                err.contains("`Option<S>` has no method `max`"),
                "{flags:?}: {err}"
            );
        }
    }
}

/// `wj check` lets the call pass; the compiled program does not build.
#[test]
fn an_own_ordering_without_ord_has_no_max() {
    for name in ["Ordering", "Result", "Option"] {
        let src = format!(
            "@derive(Debug, Clone, PartialEq)\nenum {name} {{ Low, High }}\n\nfn main() {{\n    let m = {name}::High.max({name}::Low)\n    println(\"${{m:?}}\")\n}}\n"
        );
        for flags in INTERPRETED {
            let dir = tempfile::TempDir::new().unwrap();
            let (code, out, err) = run_in(dir.path(), flags, &src);
            assert_ne!(code, Some(0), "{flags:?}: {out}");
            assert!(err.contains("no method `max`"), "{flags:?}: {err}");
        }
    }
}

/// An own `impl Ord` decides, also inside a container, whichever way the trait is named.
#[test]
fn an_own_impl_of_std_ord_decides() {
    for (import, name) in [
        ("use std::cmp::Ordering", "Ord"),
        ("use std::cmp::Ordering\nuse std::cmp::Ord", "Ord"),
        (
            "use std::cmp::Ordering\nuse std::cmp::Ord as Order",
            "Order",
        ),
    ] {
        let src = format!(
            r#"{import}

@derive(Debug, Clone, PartialEq, Eq)
struct S {{ a: int }}

impl PartialOrd for S {{
    fn partial_cmp(self, other: S) -> Option<Ordering> {{ Some(self.cmp(other)) }}
}}

impl {name} for S {{
    fn cmp(self, other: S) -> Ordering {{ other.a.cmp(self.a) }}
}}

fn main() {{
    println("${{S {{ a: 1 }}.max(S {{ a: 2 }}):?}} ${{Some(S {{ a: 1 }}).max(Some(S {{ a: 2 }})):?}}")
}}
"#
        );
        assert_prints(&INTERPRETED, &src, "S { a: 1 } Some(S { a: 1 })\n");
    }
}

#[test]
fn channel_errors_read_as_in_rust() {
    let src = r#"use std::sync::mpsc

fn main() {
    let (tx, rx) = mpsc::sync_channel::<int>(1)
    println("${tx.try_send(1):?}")
    match tx.try_send(2) { Ok(_) => println("sent"), Err(e) => println("${e} | ${e:?}") }
    drop(rx)
    match tx.try_send(3) { Ok(_) => println("sent"), Err(e) => println("${e} | ${e:?}") }
    match tx.send(4) { Ok(_) => println("sent"), Err(e) => println("${e} | ${e:?}") }
    let (tx2, rx2) = mpsc::channel::<int>()
    drop(tx2)
    match rx2.recv() { Ok(_) => println("got"), Err(e) => println("${e} | ${e:?}") }
}
"#;
    assert_all_engines_print(
        src,
        "Ok(())\n\
         sending on a full channel | TrySendError::Full(..)\n\
         sending on a closed channel | TrySendError::Disconnected(..)\n\
         sending on a closed channel | SendError { .. }\n\
         receiving on a closed channel | RecvError\n",
    );
}

/// A map's entry is a host object: held in a variable, it keeps the map and the key it was made of.
#[test]
fn a_map_entry_can_be_held() {
    let src = r#"use std::collections::HashMap

@derive(Debug, Clone)
struct Entry { n: int }

impl Entry {
    fn key(self) -> int { self.n + 1 }
}

fn main() {
    let mut m: HashMap<string, int> = HashMap::new()
    *m.entry("a").or_insert(1) += 1
    m.entry("a").and_modify(|v| *v += 10).or_insert(7)
    let e = m.entry("b")
    println("${e.key()} ${Entry { n: 1 }.key()}")
    e.or_insert(3)
    println("${m.get("a") ?? 0} ${m.get("b") ?? 0}")
}
"#;
    assert_prints(&INTERPRETED, src, "b 2\n12 3\n");
}

/// SQLite reads the parameters of its address: an access mode it does not know is an error, as in the compiled runtime,
/// and the path is the text as written.
#[test]
fn sqlite_reads_its_own_address() {
    let src = r#"use std::db

fn open(url: string) {
    match db.connect(url) {
        Ok(c) => match c.execute("create table if not exists t(a int)", []) {
            Ok(_) => println("open"),
            Err(e) => println("${e}"),
        },
        Err(e) => println("${e}"),
    }
}

fn main() {
    open("a.db")
    open("a.db?mode=bogus")
    open("a.db?mode=rwc")
    open("a.db")
    open("a.db?mode=ro")
    open("sqlite:a.db?mode=rw&cache=private")
    open("50%25#1.db?mode=rwc")
    open(":memory:")
    open("sqlite::memory:")
    open("sqlite://none.db?mode=memory")
}
"#;
    let dir = tempfile::TempDir::new().unwrap();
    let (code, out, err) = run_in(dir.path(), &["--interpret"], src);
    let missing = "error returned from database: (code: 14) unable to open database file";
    // the table exists: an open for reading runs the statement, which changes nothing
    let want = format!(
        "{missing}\nerror returned from database: (code: 1) no such access mode: bogus\nopen\nopen\nopen\nopen\nopen\nopen\nopen\nopen\n"
    );
    assert_eq!((code, out.as_str()), (Some(0), want.as_str()), "{err}");
    let mut files: Vec<String> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|f| f.unwrap().file_name().into_string().unwrap())
        .filter(|f| f.contains("db"))
        .collect();
    files.sort();
    assert_eq!(files, ["50%25#1.db", "a.db"]);
}
