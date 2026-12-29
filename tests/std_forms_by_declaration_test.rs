//! What a std method call is lowered to is decided by the declaration of the receiver's type (`std/rust_core.wji`), never
//! by the method's name: a program's own type may declare `len`, `enumerate`, `substring` or `as_str`, and its own function
//! may be called `min`. Each program here runs interpreted and compiled (`wj build`, then rustc), and both print the text
//! the program says.

#![allow(clippy::duplicate_mod)]

#[path = "common/scratch.rs"]
mod scratch;

use scratch::Scratch;
use std::path::Path;
use std::process::{Command, Output};

fn wj(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_wj"))
        .args(args)
        .current_dir(dir)
        .output()
        .expect("run wj")
}

fn text(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

/// The Rust the program compiles to.
fn emitted(dir: &Path, src: &str) -> String {
    std::fs::write(dir.join("main.wj"), src).expect("write program");
    let built = wj(dir, &["build", "main.wj", "-o", "out", "--no-cargo"]);
    std::fs::read_to_string(dir.join("out/main.rs"))
        .unwrap_or_else(|e| panic!("no output ({e}): {}\n{src}", text(&built)))
}

/// The compiled program prints `expected`.
fn prints_compiled(dir: &Path, src: &str, expected: &str) {
    let rust = emitted(dir, src);
    let compiled = Command::new("rustc")
        .args([
            "--edition",
            "2021",
            "-A",
            "warnings",
            "out/main.rs",
            "-o",
            "program",
        ])
        .current_dir(dir)
        .output()
        .expect("run rustc");
    assert!(
        compiled.status.success(),
        "rustc refuses the output:\n{}\n{rust}",
        text(&compiled)
    );
    let ran = Command::new(dir.join("program"))
        .output()
        .expect("run the compiled program");
    assert_eq!(
        String::from_utf8_lossy(&ran.stdout),
        expected,
        "compiled:\n{rust}"
    );
}

/// Both engines print `expected`.
fn prints(src: &str, expected: &str) {
    let dir = Scratch::new("std-forms");
    prints_compiled(dir.path(), src, expected);
    let run = wj(dir.path(), &["run", "main.wj"]);
    assert_eq!(
        String::from_utf8_lossy(&run.stdout),
        expected,
        "interpreted: {}\n{src}",
        text(&run)
    );
}

// ---------------------------------------------------------------------------------------------
// a program's own method or function with a std name
// ---------------------------------------------------------------------------------------------

/// `Deck` declares `method` returning `value`; the call prints it.
fn own_method(method: &str, params: &str, ret: &str, body: &str, call: &str, expected: &str) {
    prints(
        &format!("struct Deck {{ n: int }}\nimpl Deck {{\n    fn {method}(self{params}) -> {ret} {{ {body} }}\n}}\nfn main() {{\n    let d = Deck {{ n: 3 }}\n    println(\"${{d.{call}}}\")\n}}\n"),
        &format!("{expected}\n"),
    );
}

#[test]
fn an_own_reversed_is_called() {
    own_method("reversed", "", "int", "self.n * 10", "reversed()", "30");
}

#[test]
fn an_own_enumerate_is_called() {
    own_method("enumerate", "", "int", "self.n + 100", "enumerate()", "103");
}

#[test]
fn an_own_substring_is_called() {
    own_method(
        "substring",
        ", a: int, b: int",
        "int",
        "a * 100 + b + self.n",
        "substring(1, 2)",
        "105",
    );
}

#[test]
fn an_own_as_str_is_called() {
    own_method("as_str", "", "string", "\"deck\"", "as_str()", "deck");
}

#[test]
fn an_own_as_str_is_matched_on() {
    prints(
        "struct Deck { n: int }\nimpl Deck {\n    fn as_str(self) -> string { \"three\" }\n}\nfn main() {\n    let d = Deck { n: 3 }\n    match d.as_str() {\n        \"three\" => println(\"own\"),\n        _ => println(\"other\"),\n    }\n}\n",
        "own\n",
    );
}

#[test]
fn an_own_collect_is_called() {
    own_method("collect", "", "int", "self.n + 4", "collect()", "7");
}

#[test]
fn an_own_entry_is_given_the_text_it_declares() {
    prints(
        "struct Log { n: int }\nimpl Log {\n    fn entry(self, key: string) -> string { \"own ${key}\" }\n}\nfn main() {\n    let log = Log { n: 1 }\n    for word in \"a b\".split(\" \") { println(\"${log.entry(word)}\") }\n}\n",
        "own a\nown b\n",
    );
}

#[test]
fn an_own_contains_is_called() {
    own_method(
        "contains",
        ", x: string",
        "bool",
        "x == \"q\"",
        "contains(\"q\")",
        "true",
    );
}

#[test]
fn an_own_unwrap_or_is_called() {
    own_method(
        "unwrap_or",
        ", d: string",
        "string",
        "\"own ${d}\"",
        "unwrap_or(\"z\")",
        "own z",
    );
}

#[test]
fn an_own_map_err_is_given_its_own_closure() {
    own_method(
        "map_err",
        ", f: fn(int) -> int",
        "int",
        "f(self.n)",
        "map_err(|x| x + 1)",
        "4",
    );
}

#[test]
fn an_own_next_with_a_default_is_its_own_type() {
    prints(
        "struct Tape { n: int }\nimpl Tape {\n    fn next(self) -> Option<int> { Some(self.n) }\n    fn last(self) -> Option<string> { None }\n}\nfn main() {\n    let t = Tape { n: 9 }\n    println(\"${t.next().unwrap_or(0)} ${t.last().unwrap_or(\"end\")}\")\n}\n",
        "9 end\n",
    );
}

/// The text iterators' `split(..).next().unwrap_or("lit")` keeps the literal a slice; an own type's payload is an owned text.
#[test]
fn an_own_split_and_next_are_no_text_iterator() {
    prints(
        r##"struct Tape { left: string }
impl Tape {
    fn split(self, by: string) -> Tape { Tape { left: "${self.left}${by}" } }
    fn next(self) -> Option<string> { Some(self.left.clone()) }
}
fn main() {
    let t = Tape { left: "a" }
    println("${t.split("-").next().unwrap_or("end")}")
}
"##,
        "a-\n",
    );
}

/// The argument of the receiver spells an iterator of text; the default is the parameter the program declares.
#[test]
fn an_own_unwrap_or_takes_an_owned_text() {
    prints(
        r##"struct Count { n: int }
impl Count {
    fn unwrap_or(self, d: string) -> string { d }
}
fn count(n: usize) -> Count { Count { n: n as int } }
fn main() {
    let s = "a b"
    println("${count(s.split_whitespace().count()).unwrap_or("z")}")
}
"##,
        "z\n",
    );
}

/// A local named `strings` is not the std module of that name.
#[test]
fn an_own_collect_after_a_local_named_strings_is_called() {
    prints(
        r##"struct Pieces { n: int }
struct Row { n: int }
impl Row {
    fn collect(self) -> int { self.n * 10 }
}
impl Pieces {
    fn chars(self, t: string) -> Row { Row { n: self.n + t.len() as int } }
}
fn main() {
    let strings = Pieces { n: 1 }
    println("${strings.chars("ab").collect()}")
}
"##,
        "30\n",
    );
}

/// `f: fn(int) -> string` is given an owned text, whatever the method is called.
#[test]
fn a_literal_a_closure_gives_is_owned_where_the_declaration_says_text() {
    for method in ["map_err", "apply"] {
        prints(
            &format!("struct Log {{ n: int }}\nimpl Log {{\n    fn {method}(self, f: fn(int) -> string) -> int {{ f(self.n).len() as int }}\n}}\nfn main() {{\n    let log = Log {{ n: 1 }}\n    println(\"${{log.{method}(|_| \"four\")}}\")\n}}\n"),
            "4\n",
        );
    }
}

/// The two answers differ on purpose: `len() == 0` read as `is_empty()` prints `false`.
#[test]
fn an_own_len_is_not_read_as_is_empty() {
    prints(
        "struct Shelf { n: int }\nimpl Shelf {\n    fn len(self) -> usize { 0 }\n    fn capacity(self) -> usize { 0 }\n    fn is_empty(self) -> bool { false }\n}\nfn main() {\n    let s = Shelf { n: 1 }\n    println(\"${s.len() == 0} ${s.capacity() == 0} ${s.len() != 0} ${s.len() > 0}\")\n}\n",
        "true true false false\n",
    );
}

/// A type with a std name is the program's when the program declares it.
#[test]
fn an_own_list_type_is_no_std_list() {
    prints(
        "struct List<T> { items: Vec<T> }\nimpl<T> List<T> {\n    fn len(self) -> usize { 0 }\n    fn is_empty(self) -> bool { false }\n    fn enumerate(self) -> int { 8 }\n}\nfn main() {\n    let own: List<int> = List { items: [1] }\n    println(\"${own.len() == 0} ${own.enumerate()}\")\n}\n",
        "true 8\n",
    );
}

/// The program's `min` is not the smaller one, so a replaced call prints another number.
#[test]
fn an_own_min_function_is_called() {
    prints(
        "fn min(a: f64, b: f64) -> f64 { if a < b { a * 10.0 } else { b * 10.0 } }\nfn main() {\n    println(\"${min(1.5, 2.5)}\")\n}\n",
        "15\n",
    );
}

// ---------------------------------------------------------------------------------------------
// the std forms themselves
// ---------------------------------------------------------------------------------------------

/// Rust's `std::cmp::min` takes no float, and an integer call is no float call.
#[test]
fn the_std_min_and_max_take_floats_integers_and_text() {
    prints(
        "use std::cmp::min\nuse std::cmp::max as biggest\nfn low(a: f32, b: f32) -> f32 { min(a, b) }\nfn main() {\n    let b: f32 = 2.0\n    let d: f32 = min(1.5, 2.5)\n    println(\"${min(1.5, 2.5)} ${min(b, 1.0)} ${d} ${low(3.0, 4.0)} ${biggest(1.5, 2.5)}\")\n    println(\"${min(4, 3)} ${biggest(4, 3)} ${min(\"b\", \"a\")}\")\n}\n",
        "1.5 1 1.5 3 2.5\n3 4 a\n",
    );
}

/// `enumerate` iterates a collection; on an iterator there is nothing left to iterate.
#[test]
fn enumerate_iterates_a_collection_and_counts_an_iterator() {
    prints(
        "fn main() {\n    let xs = [5, 6]\n    for (i, x) in xs.enumerate() { println(\"${i} ${x}\") }\n    for (i, x) in xs.map(|x| x * 2).enumerate() { println(\"${i} ${x}\") }\n    for (i, p) in \"a,b\".split(\",\").enumerate() { println(\"${i} ${p}\") }\n    for (i, c) in \"cd\".chars().enumerate() { println(\"${i} ${c}\") }\n    for (i, n) in (7..9).enumerate() { println(\"${i} ${n}\") }\n}\n",
        "0 5\n1 6\n0 10\n1 12\n0 a\n1 b\n0 c\n1 d\n0 7\n1 8\n",
    );
}

#[test]
fn a_length_compared_with_zero_is_emptiness_on_every_std_collection() {
    let src = "use std::collections::{HashMap, HashSet, VecDeque, BTreeMap, BTreeSet}\nfn main() {\n    let v: Vec<int> = []\n    let s = \"x\"\n    let m: HashMap<string, int> = HashMap::new()\n    let h: HashSet<int> = HashSet::new()\n    let d: VecDeque<int> = VecDeque::new()\n    let b: BTreeMap<int, int> = BTreeMap::new()\n    let t: BTreeSet<int> = BTreeSet::new()\n    println(\"${v.len() == 0} ${s.len() == 0} ${m.len() > 0} ${h.len() != 0} ${d.len() == 0} ${b.len() == 0} ${t.len() == 0}\")\n}\n";
    prints(src, "true false false false true true true\n");
    let dir = Scratch::new("std-forms");
    assert_eq!(
        emitted(dir.path(), src).matches(".is_empty()").count(),
        7,
        "each length test is an emptiness test"
    );
}

#[test]
fn the_std_substring_and_as_str_print_the_same() {
    prints(
        "fn main() {\n    let s = \" hello \"\n    let i = 2\n    println(\"[${s.substring(1, 4)}] [${s.substring(i, i + 2)}] [${s.substring(1, 6).len()}] [${s.as_str()}]\")\n}\n",
        "[hel] [el] [5] [ hello ]\n",
    );
}

/// Nothing else says what `collect` gathers into.
#[test]
fn a_collect_in_a_chain_gathers_a_list() {
    prints("fn main() {\n    let v: Vec<int> = [1, 2, 3]\n    println(\"${v.filter(|x| x > 1).collect().len()}\")\n}\n", "2\n");
}

/// `reversed` is a removed spelling (`rev()`), refused by the interpreter and `wj check`; a plain build still lowers it.
#[test]
fn the_std_reversed_gives_the_list_backwards() {
    let dir = Scratch::new("std-forms");
    prints_compiled(dir.path(), "fn main() {\n    let v: Vec<int> = [1, 2, 3]\n    for x in v.reversed() { println(\"${x}\") }\n}\n", "3\n2\n1\n");
}

#[test]
fn the_text_forms_of_the_std_print_the_same() {
    prints(
        "fn first_word(s: string) -> string { s.split(\" \").next().unwrap_or(\"-\").to_string() }\nfn main() {\n    let names = [\"a\", \"b\"]\n    let owned: Vec<string> = [\"c\".to_string()]\n    println(\"${names.contains(\"b\")} ${owned.contains(\"b\")} ${first_word(\"hi there\")}\")\n    let t = \"key=value\"\n    match t.as_str() {\n        \"key=value\" => println(\"${t.as_str()}\"),\n        _ => println(\"other\"),\n    }\n}\n",
        "true false hi\nkey=value\n",
    );
}

/// A by-value key given a borrowed piece of text, and a closure that gives an error text: both are owned values.
#[test]
fn a_borrowed_key_and_a_literal_error_are_owned() {
    prints(
        "use std::collections::HashMap\nfn read(s: string) -> Result<int, string> { s.parse::<int>().map_err(|_| \"no number\") }\nfn main() {\n    let mut counts: HashMap<string, int> = HashMap::new()\n    for word in \"a b a\".split(\" \") {\n        *counts.entry(word).or_insert(0) += 1\n    }\n    println(\"${counts.get(\"a\").unwrap_or(0)}\")\n    match read(\"x\") {\n        Ok(n) => println(\"${n}\"),\n        Err(e) => println(\"${e}\"),\n    }\n}\n",
        "2\nno number\n",
    );
}

/// The type of a file read's `unwrap_or("")` is not known to the compiler. The method's name decides nothing, although one std
/// type declares each: the call is written as it stands, and with the type stated it is the text's method.
#[test]
fn a_method_on_a_receiver_of_unknown_type_is_written_as_it_stands() {
    let program = |ty: &str| {
        format!(
            "fn main() {{\n    let text{ty} = std::fs::read_to_string(\"/dev/null\").unwrap_or(\"ab\")\n    for line in text.lines() {{\n        let words: Vec<string> = line.split_whitespace().collect()\n        println(\"${{words.len()}}\")\n    }}\n}}\n"
        )
    };
    let dir = Scratch::new("std-forms-unknown");
    let unknown = emitted(dir.path(), &program(""));
    assert!(
        unknown.contains("line.split_whitespace().collect()"),
        "a std form was picked by the method's name:\n{unknown}"
    );
    let known = emitted(dir.path(), &program(": string"));
    assert!(
        !known.contains("line.split_whitespace().collect()"),
        "the text's `split_whitespace` yields borrowed pieces, and the list owns them:\n{known}"
    );
}

/// `rest` has the type std declares for `substring`, so the next `substring` on it is the text's; a binding of the same name
/// has a type of its own.
#[test]
fn a_local_has_the_type_std_declares_for_its_value() {
    prints(
        r#"
struct Cards { n: int }
impl Cards {
    fn substring(self, a: int, b: int) -> string { "cards ${self.n + a + b}" }
}
fn inner(text: string) -> string {
    match text.find("b") {
        Some(at) => {
            let rest = text.substring(at, text.len())
            let part = rest.substring(1, rest.len())
            part.substring(0, 2)
        }
        None => "",
    }
}
fn main() {
    println(inner("abcdef"))
    let word = inner("abcdefg")
    let rest = word.substring(0, 2)
    let own = [Cards { n: 1 }, Cards { n: 2 }]
    for rest in own {
        println(rest.substring(1, 1))
    }
    println(rest.substring(0, 1))
}
"#,
        "cd\ncards 3\ncards 4\nc\n",
    );
}
