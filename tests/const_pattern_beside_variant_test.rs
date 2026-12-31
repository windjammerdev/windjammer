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
    feature = "integration_tests",
))]

//! A constant in a pattern compares with its value, also where an enum in scope has a variant of the same name
//! (`const EMPTY: int = 0` beside `enum Slot { EMPTY, Full }`). The Rust backend took such a name for the variant wherever one
//! enum had it, and rustc refused `match n { Slot::EMPTY => .. }` on an `int` (E0308). The declarations in scope decide, and the
//! type of the matched value where a constant and a variant are both possible; a variant that no constant hides stays one.
//!
//! Every program is compiled, checked by rustc and run; the expected output is written by hand from the rule above.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

fn text(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

fn write(root: &Path, files: &[(&str, &str)]) {
    for (name, source) in files {
        let path = root.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, source).unwrap();
    }
}

fn build(input: &Path, out: &Path) {
    let built = Command::new(env!("CARGO_BIN_EXE_wj"))
        .arg("build")
        .arg(input)
        .arg("-o")
        .arg(out)
        .arg("--no-cargo")
        .output()
        .unwrap();
    assert!(built.status.success(), "wj build failed:\n{}", text(&built));
}

fn generated(dir: &Path) -> String {
    let mut found = Vec::new();
    let mut dirs = vec![dir.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                dirs.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") {
                found.push(format!(
                    "// {}\n{}",
                    path.display(),
                    fs::read_to_string(&path).unwrap()
                ));
            }
        }
    }
    found.sort();
    found.join("\n")
}

/// Compile the program at `input` (a source directory, or its `main.wj` alone) and check what it prints.
#[track_caller]
fn compiled_prints(input: &Path, expected: &str) {
    let tmp = tempfile::tempdir().unwrap();
    let out = tmp.path().join("out");
    build(input, &out);
    let program = tmp.path().join("program");
    let rustc = Command::new("rustc")
        .args(["--edition", "2021", "-A", "warnings"])
        .arg(out.join("main.rs"))
        .arg("-o")
        .arg(&program)
        .output()
        .unwrap();
    assert!(
        rustc.status.success(),
        "rustc refused {}:\n{}\n{}",
        input.display(),
        text(&rustc),
        generated(&out)
    );
    assert_eq!(
        text(&Command::new(&program).output().unwrap()),
        expected,
        "{}:\n{}",
        input.display(),
        generated(&out)
    );
}

/// Built as a project and as a lone entry file: the two builds hand the generator its declarations in different ways.
#[track_caller]
fn both_builds_print(files: &[(&str, &str)], expected: &str) {
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("src");
    write(&src, files);
    compiled_prints(&src, expected);
    compiled_prints(&src.join("main.wj"), expected);
}

#[test]
fn a_constant_is_compared_beside_an_unrelated_variant_of_its_name() {
    let main = r#"
const EMPTY: int = 0

enum Slot {
    EMPTY,
    Full,
}

fn number(n: int) -> string {
    match n {
        EMPTY => "empty",
        _ => "other",
    }
}

fn slot(s: Slot) -> string {
    match s {
        Slot::EMPTY => "slot empty",
        Slot::Full => "slot full",
    }
}

fn main() {
    println(number(0))
    println(number(1))
    println(slot(Slot::EMPTY))
    println(slot(Slot::Full))
}
"#;
    both_builds_print(
        &[("main.wj", main)],
        "empty\nother\nslot empty\nslot full\n",
    );
}

#[test]
fn a_constant_is_compared_in_every_place_a_pattern_can_stand() {
    let main = r#"
const EMPTY: int = 0
const Full: int = 7
const Letter: char = 'x'
const Name: string = "ann"

enum Slot { EMPTY, Full, Letter, Name }

struct Cell { n: int, k: int }

enum Msg { Put(int), Pair(int, int), Named { n: int }, Quit }

fn either(n: int) -> string { match n { EMPTY | Full => "one of them", 1 | 2 => "small", _ => "other" } }
fn some(n: Option<int>) -> string { match n { Some(EMPTY) => "some empty", Some(_) => "some", None => "none" } }
fn pair(a: int, b: int) -> string { match (a, b) { (EMPTY, Full) => "empty full", (EMPTY, _) => "empty first", (_, Full) => "full last", _ => "other" } }
fn cell(c: Cell) -> string { match c { Cell { n: EMPTY, k } => "empty ${k}", Cell { n: Full, .. } => "full", _ => "other" } }
fn msg(m: Msg) -> string {
    match m {
        Msg::Put(EMPTY) => "put empty",
        Msg::Put(_) => "put",
        Msg::Pair(EMPTY, Full) => "pair",
        Msg::Pair(_, _) => "other pair",
        Msg::Named { n: Full } => "named full",
        Msg::Named { .. } => "named",
        Msg::Quit => "quit",
    }
}
fn if_let(n: int) -> string { if let EMPTY = n { "if empty" } else { "if other" } }
fn guarded(n: int, on: bool) -> string { match n { EMPTY if on => "on", EMPTY => "off", _ => "other" } }
fn is_full(n: int) -> bool { match n { Full => true, _ => false } }
fn is_not_full(n: int) -> bool { match n { Full => false, _ => true } }
fn letter(c: char) -> string { match c { Letter => "letter", _ => "other" } }
fn name(s: string) -> string { match s { Name => "name", _ => "other" } }
impl Cell { fn size(self) -> string { match self.n { EMPTY => "no size", _ => "size ${self.n}" } } }

fn main() {
    println("${either(0)}, ${either(7)}, ${either(2)}, ${either(9)}")
    println("${some(Some(0))}, ${some(Some(1))}, ${some(None)}")
    println("${pair(0, 7)}, ${pair(0, 1)}, ${pair(1, 7)}, ${pair(1, 1)}")
    println("${cell(Cell { n: 0, k: 4 })}, ${cell(Cell { n: 7, k: 1 })}, ${cell(Cell { n: 1, k: 1 })}")
    println("${msg(Msg::Put(0))}, ${msg(Msg::Put(3))}, ${msg(Msg::Pair(0, 7))}, ${msg(Msg::Pair(1, 1))}")
    println("${msg(Msg::Named { n: 7 })}, ${msg(Msg::Named { n: 1 })}, ${msg(Msg::Quit)}")
    println("${if_let(0)}, ${if_let(1)}, ${guarded(0, true)}, ${guarded(0, false)}, ${guarded(2, true)}")
    println("${is_full(7)}, ${is_full(1)}, ${is_not_full(7)}, ${is_not_full(1)}")
    println("${letter('x')}, ${letter('y')}, ${name("ann")}, ${name("bob")}")
    println("${Cell { n: 0, k: 0 }.size()}, ${Cell { n: 3, k: 0 }.size()}")
    let mut n = 0
    while let EMPTY = n { n += 1 }
    let twice = |x: int| match x { Full => 14, _ => 0 }
    println("${n}, ${twice(7)}, ${twice(1)}")
}
"#;
    let expected = "one of them, one of them, small, other\n\
        some empty, some, none\n\
        empty full, empty first, full last, other\n\
        empty 4, full, other\n\
        put empty, put, pair, other pair\n\
        named full, named, quit\n\
        if empty, if other, on, off, other\n\
        true, false, false, true\n\
        letter, other, name, other\n\
        no size, size 3\n\
        1, 14, 0\n";
    both_builds_print(&[("main.wj", main)], expected);
}

/// The constant in scope decides wherever it is declared: imported by name, under an alias, through a glob or a re-export,
/// by a path, or in an inline module. One that is not in scope hides nothing.
#[test]
fn a_constant_of_another_module_is_compared_where_it_is_in_scope() {
    let limits = "pub const EMPTY: int = 0\npub const Full: int = 7\n";
    let api = "pub use crate::limits::Full\npub use crate::limits::Full as Big\n";
    let globbed = r#"
use crate::limits::*

pub enum Bag { EMPTY, Full }

pub fn number(n: int) -> string { match n { EMPTY => "empty", Full => "full", _ => "other" } }
"#;
    let main = r#"
use crate::limits::EMPTY
use crate::limits::Full as TOP
use crate::api::Full
use crate::api::Big as Largest

mod limits
mod api
mod globbed
mod variants

enum Slot { EMPTY, TOP, Full, Inner, Largest }

mod inline {
    pub const Inner: int = 3
    pub fn number(n: int) -> string { match n { Inner => "inner", _ => "other" } }
    pub struct Box3 { pub n: int }
    impl Box3 { pub fn kind(self) -> string { match self.n { Inner => "box inner", _ => "box other" } } }
}

fn by_name(n: int) -> string { match n { EMPTY => "empty", _ => "other" } }
fn by_alias(n: int) -> string { match n { TOP => "top", _ => "other" } }
fn by_reexport(n: int) -> string { match n { Full => "full", _ => "other" } }
fn by_second_alias(n: int) -> string { match n { Largest => "largest", _ => "other" } }
fn by_path(n: int) -> string { match n { limits::EMPTY => "empty", crate::limits::Full => "full", _ => "other" } }
fn inner_slot(s: Slot) -> string { match (s, 1) { (Inner, _) => "slot inner", _ => "other" } }

fn main() {
    println("${by_name(0)} ${by_name(1)} ${by_alias(7)} ${by_alias(0)} ${by_reexport(7)} ${by_reexport(0)}")
    println("${by_path(0)} ${by_path(7)} ${by_path(1)}")
    println("${globbed::number(0)} ${globbed::number(7)} ${globbed::number(1)}")
    println("${inline::number(3)} ${inline::number(1)} ${inner_slot(Slot::Inner)} ${inner_slot(Slot::TOP)}")
    println("${by_second_alias(7)} ${by_second_alias(0)} ${inline::Box3 { n: 3 }.kind()} ${inline::Box3 { n: 1 }.kind()}")
    println(variants::all())
}
"#;
    // `limits` is not imported here: both names are the variants
    let variants = r#"
enum Tank { EMPTY, Full, Leaking }

fn plain(t: Tank) -> string { match t { EMPTY => "tank empty", Full => "tank full", Leaking => "tank leaking" } }

pub fn all() -> string { "${plain(Tank::EMPTY)}, ${plain(Tank::Full)}, ${plain(Tank::Leaking)}" }
"#;
    let files = [
        ("main.wj", main),
        ("limits.wj", limits),
        ("api.wj", api),
        ("globbed.wj", globbed),
        ("variants.wj", variants),
    ];
    let expected = "empty other top other full other\n\
        empty full other\n\
        empty full other\n\
        inner other slot inner other\n\
        largest other box inner box other\n\
        tank empty, tank full, tank leaking\n";
    both_builds_print(&files, expected);
}

/// Where a constant and a variant are both possible, the type of the matched part decides: an `int` constant is no value
/// of `Slot`. A constant that is a `Slot` itself is compared (as in Rust, where the variant alone is not in scope).
#[test]
fn the_matched_type_tells_a_constant_from_a_variant() {
    let main = r#"
const EMPTY: int = 0

enum Slot { EMPTY, Full }

struct Cell { s: Slot, n: int }

enum Msg { Put(Slot, int), Named { s: Slot, n: int } }

type Place = Lamp
const Off: Place = Lamp::On

enum Lamp { On, Off, Broken }

fn number(n: int) -> string { match n { EMPTY => "zero", _ => "more" } }
fn slot(s: Slot) -> string { match s { EMPTY => "empty", Full => "full" } }
fn pair(s: Slot, n: int) -> string { match (s, n) { (EMPTY, EMPTY) => "both", (EMPTY, _) => "slot", (_, EMPTY) => "int", _ => "none" } }
fn deep(s: Slot, n: int) -> string { match ((s, n), n) { ((EMPTY, EMPTY), EMPTY) => "all", _ => "not all" } }
fn cell(c: Cell) -> string { match c { Cell { s: EMPTY, n: EMPTY } => "both", Cell { s: Full, n: EMPTY } => "int", _ => "none" } }
fn msg(m: Msg) -> string {
    match m {
        Msg::Put(EMPTY, EMPTY) => "put both",
        Msg::Put(_, _) => "put",
        Msg::Named { s: EMPTY, n: EMPTY } => "named both",
        Msg::Named { .. } => "named",
    }
}
fn lamp(l: Lamp) -> string { match l { Off => "the constant", _ => "another" } }

fn main() {
    println("${number(0)} ${number(1)} ${slot(Slot::EMPTY)} ${slot(Slot::Full)}")
    println("${pair(Slot::EMPTY, 0)} ${pair(Slot::EMPTY, 1)} ${pair(Slot::Full, 0)} ${pair(Slot::Full, 1)}")
    println("${deep(Slot::EMPTY, 0)}, ${deep(Slot::Full, 0)}")
    println("${cell(Cell { s: Slot::EMPTY, n: 0 })} ${cell(Cell { s: Slot::Full, n: 0 })} ${cell(Cell { s: Slot::Full, n: 1 })}")
    println("${msg(Msg::Put(Slot::EMPTY, 0))}, ${msg(Msg::Put(Slot::Full, 0))}")
    println("${msg(Msg::Named { s: Slot::EMPTY, n: 0 })}, ${msg(Msg::Named { s: Slot::EMPTY, n: 1 })}")
    println("${lamp(Lamp::On)}, ${lamp(Lamp::Off)}, ${lamp(Lamp::Broken)}")
}
"#;
    let expected = "zero more empty full\n\
        both slot int none\n\
        all, not all\n\
        both int none\n\
        put both, put\n\
        named both, named\n\
        the constant, another, another\n";
    both_builds_print(&[("main.wj", main)], expected);
}

/// A constant declared in a function body is in scope to the end of its block and no further.
#[test]
fn a_constant_of_a_function_body_ends_with_its_block() {
    let main = r#"
enum Slot { EMPTY, Full }

fn walk(n: int, s: Slot) -> string {
    if n > 100 {
        const EMPTY: int = 500
        return match n { EMPTY => "five hundred", _ => "large" }
    }
    let mut out = ""
    for i in 0..2 {
        const EMPTY: int = 1
        match i {
            EMPTY => { out += "one " },
            _ => { out += "not one " },
        }
    }
    match (s, n) { (EMPTY, _) => "${out}slot empty", _ => "${out}slot full" }
}

fn renamed(s: Slot, inside: bool) -> string {
    if inside {
        const EMPTY: Slot = Slot::Full
        return match s { EMPTY => "the constant", _ => "another" }
    }
    while inside {
        const Full: Slot = Slot::EMPTY
        return match s { Full => "the other constant", _ => "another" }
    }
    match s { EMPTY => "slot empty", Full => "slot full" }
}

fn after(s: Slot) -> string { match (s, 1) { (EMPTY, 1) => "slot empty", _ => "slot full" } }

fn main() {
    println("${walk(500, Slot::EMPTY)}, ${walk(200, Slot::EMPTY)}")
    println("${walk(1, Slot::EMPTY)}, ${walk(1, Slot::Full)}")
    println("${renamed(Slot::Full, true)}, ${renamed(Slot::EMPTY, true)}")
    println("${renamed(Slot::Full, false)}, ${renamed(Slot::EMPTY, false)}")
    println("${after(Slot::EMPTY)}, ${after(Slot::Full)}")
}
"#;
    let expected = "five hundred, large\n\
        not one one slot empty, not one one slot full\n\
        the constant, another\n\
        slot full, slot empty\n\
        slot empty, slot full\n";
    both_builds_print(&[("main.wj", main)], expected);
}

/// The control: names that no constant has are the variants, whatever they are spelled like.
#[test]
fn a_variant_that_no_constant_hides_stays_a_variant() {
    let main = r#"
const LIMIT: int = 3

enum Slot { EMPTY, Full, NOT_SET }

enum Bag { EMPTY, Heavy }

fn slot(s: Slot) -> string { match s { EMPTY => "empty", Full => "full", NOT_SET => "not set" } }
fn if_let(s: Slot) -> string { if let NOT_SET = s { "if not set" } else { "if set" } }
fn pair(s: Slot, n: int) -> string { match (s, n) { (NOT_SET, LIMIT) => "not set at the limit", (Full, _) => "full", _ => "other" } }
fn two(s: Slot, b: Bag) -> string { match (s, b) { (EMPTY, EMPTY) => "both empty", (Full, EMPTY) => "bag empty", _ => "other" } }

fn main() {
    println("${slot(Slot::EMPTY)}, ${slot(Slot::Full)}, ${slot(Slot::NOT_SET)}")
    println("${if_let(Slot::NOT_SET)}, ${if_let(Slot::Full)}")
    println("${pair(Slot::NOT_SET, 3)}, ${pair(Slot::NOT_SET, 1)}, ${pair(Slot::Full, 3)}")
    println("${two(Slot::EMPTY, Bag::EMPTY)}, ${two(Slot::Full, Bag::EMPTY)}, ${two(Slot::EMPTY, Bag::Heavy)}")
}
"#;
    let expected = "empty, full, not set\n\
        if not set, if set\n\
        not set at the limit, other, full\n\
        both empty, bag empty, other\n";
    both_builds_print(&[("main.wj", main)], expected);
}

/// A dependency's constants are known by its metadata: imported by name, under an alias or through a glob. Its enum's variant
/// imported by name is no constant.
#[test]
fn a_constant_of_a_dependency_is_compared() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let app = "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n[dependencies]\nlimits = { path = \"../limits\" }\n";
    let globbed = r#"
use limits::*

pub enum Bag { EMPTY, Top, Other }

pub fn number(n: int) -> string { match (n, 1) { (EMPTY, _) => "empty", (Top, _) => "top", _ => "other" } }
pub fn bag(b: Bag) -> string { match (b, 1) { (EMPTY, _) => "bag empty", (Other, _) => "bag other", _ => "bag top" } }
"#;
    let named = r#"
use limits::EMPTY
use limits::Top as Full
use limits::Kind
use limits::Kind::Beta

pub enum Slot { EMPTY, Full, Beta }

pub fn number(n: int) -> string { match n { EMPTY => "empty", Full => "full", _ => "other" } }
pub fn kind(k: Kind) -> string { match k { Beta => "beta", _ => "alpha" } }
"#;
    write(
        dir,
        &[
            (
                "limits/wj.toml",
                "[package]\nname = \"limits\"\nversion = \"0.1.0\"\n",
            ),
            (
                "limits/src/lib.wj",
                "pub const EMPTY: int = 0\npub const Top: int = 7\npub enum Kind { Alpha, Beta }\n",
            ),
            ("app/wj.toml", app),
            ("app/src/lib.wj", "pub mod globbed\npub mod named\n"),
            ("app/src/globbed.wj", globbed),
            ("app/src/named.wj", named),
        ],
    );
    let out = dir.join("out");
    build(&dir.join("app/src"), &out);
    let read = |name: &str| {
        fs::read_to_string(out.join(name))
            .unwrap_or_else(|_| panic!("no {name}:\n{}", generated(&out)))
    };
    let globbed = read("globbed.rs");
    for arm in [
        "(EMPTY, _) => String::from(\"empty\")",
        "(Top, _) => String::from(\"top\")",
        "(Bag::EMPTY, _) =>",
        "(Bag::Other, _) =>",
    ] {
        assert!(globbed.contains(arm), "no arm `{arm}`:\n{globbed}");
    }
    let named = read("named.rs");
    for arm in [" EMPTY => ", " Full => ", "Beta => "] {
        assert!(named.contains(arm), "no arm `{arm}`:\n{named}");
    }
    assert!(
        !named.contains("Slot::"),
        "a constant, or the dependency's variant, taken for the local enum's:\n{named}"
    );
}
