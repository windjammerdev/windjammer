#![cfg(any(
    not(any(
        feature = "parser_tests",
        feature = "analyzer_tests",
        feature = "codegen_tests",
        feature = "interpreter_tests",
        feature = "conformance_tests",
        feature = "integration_tests",
    )),
    feature = "analyzer_tests",
))]

//! The integer inference reads a method's parameter and result types from the method's declaration: the program's own
//! `impl`, else `std/rust_core.wji`. It knows no method by name, and a type parameter is bound by its position, not by
//! the letter it is called.
//!
//! `assert_widths` asks the inference alone, before the IR solver and the code generator; the other tests run whole programs
//! in both engines.

use std::process::Command;
use tempfile::TempDir;
use windjammer::typing::core_surface::CoreSurface;
use windjammer::{lexer, parser, type_inference};

const WJ: &str = env!("CARGO_BIN_EXE_wj");

/// The integer inference gives each literal of `source` the width `expected` writes on it (`7_u8`; each number occurs once).
fn assert_widths(source: &str, expected: &[&str]) {
    assert_widths_under(CoreSurface::parse(), source, expected);
}

/// [`assert_widths`] with the std methods that `surface` declares.
fn assert_widths_under(surface: CoreSurface, source: &str, expected: &[&str]) {
    let tokens = lexer::Lexer::new(source).tokenize_with_locations();
    let mut parser =
        parser::Parser::new_with_source(tokens, "test.wj".to_string(), source.to_string());
    let program = parser.parse().expect("parses");
    let mut inference = type_inference::IntInference::with_core_surface(surface);
    inference.infer_program(&program);
    assert!(inference.errors.is_empty(), "{:?}", inference.errors);
    for literal in expected {
        let (number, width) = literal.split_once('_').expect("a suffixed literal");
        let at = source
            .find(number)
            .unwrap_or_else(|| panic!("`{number}` is in the program"));
        let line = source[..at].matches('\n').count() + 1;
        let col = at - source[..at].rfind('\n').map_or(0, |newline| newline + 1) + 1;
        let found: Vec<&str> = inference
            .inferred_types
            .iter()
            .filter(|(id, _)| (id.line, id.col) == (line, col))
            .map(|(_, ty)| ty.rust_suffix())
            .collect();
        assert_eq!(found, [width], "`{number}` at {line}:{col} of:\n{source}");
    }
}

fn run(source: &str, engine: &str) -> String {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("main.wj");
    std::fs::write(&file, source).unwrap();
    let out = Command::new(WJ)
        .args(["run", engine, "--no-lint"])
        .arg(&file)
        .current_dir(dir.path())
        .output()
        .expect("wj runs");
    assert!(
        out.status.success(),
        "{engine}:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).to_string()
}

fn assert_both_engines_print(source: &str, expected: &str) {
    for engine in ["--interpret", "--compiled"] {
        assert_eq!(run(source, engine), expected, "{engine}");
    }
}

/// Integer methods take and return the receiver's width where `trait Integer<T>` says `T`, and what it says elsewhere.
#[test]
fn integer_methods_follow_their_declaration() {
    assert_widths(
        r#"
fn f(a: u8, b: i16) -> u8 {
    let low = a.clamp(11, 12)
    let next = a.checked_add(13).unwrap_or(14)
    let near = b.min(15)
    let power = b.pow(19)
    low
}
"#,
        &["11_u8", "12_u8", "13_u8", "14_u8", "15_i16", "19_u32"],
    );
}

/// Option and list methods: the payload and the element come from the declaration's `T`.
#[test]
fn option_and_list_methods_follow_their_declaration() {
    assert_widths(
        r#"
fn f(list: Vec<u8>, found: Option<u16>) -> bool {
    let first = list.first().copied().unwrap_or(21)
    let at = list.get(22).copied().unwrap_or(23)
    let or = found.unwrap_or(24)
    list.contains(&25)
}
"#,
        &["21_u8", "22_usize", "23_u8", "24_u16", "25_u8"],
    );
}

/// A map's key and value types are the ones it is written with.
#[test]
fn map_methods_follow_their_declaration() {
    assert_widths(
        r#"
use std::collections::HashMap

fn f(names: HashMap<u16, u8>) -> u8 {
    let mut names = names
    names.insert(31, 32)
    names.remove(&33)
    names.get(&34).copied().unwrap_or(35)
}
"#,
        &["31_u16", "32_u8", "33_u16", "34_u16", "35_u8"],
    );
}

/// The declaration decides: another one gives other widths, and the letters it calls its type parameters give the same.
#[test]
fn a_changed_declaration_changes_the_widths() {
    let std_methods =
        std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/std/rust_core.wji")).unwrap();
    let changed = |changes: &[(&str, &str)]| {
        let text = changes
            .iter()
            .fold(std_methods.clone(), |text, (from, to)| {
                assert!(text.contains(from), "`{from}` is declared");
                text.replacen(from, to, 1)
            });
        CoreSurface::parse_source(&text)
    };
    let power = "fn f(b: i16) -> i16 {\n    let power = b.pow(61)\n    power\n}\n";
    assert_widths(power, &["61_u32"]);
    assert_widths_under(
        changed(&[(
            "fn pow(self, exp: u32) -> T;",
            "fn pow(self, exp: u8) -> T;",
        )]),
        power,
        &["61_u8"],
    );

    let insert =
        "fn f(names: HashMap<u16, u8>) {\n    let mut names = names\n    names.insert(62, 63)\n}\n";
    let (head, row) = (
        "pub trait HashMap<K, V> {",
        "fn insert(&mut self, key: K, value: V) -> Option<V>;",
    );
    assert_widths(insert, &["62_u16", "63_u8"]);
    let swapped = "fn insert(&mut self, key: V, value: K) -> Option<K>;";
    assert_widths_under(changed(&[(row, swapped)]), insert, &["62_u8", "63_u16"]);
    assert_widths_under(
        changed(&[(head, "pub trait HashMap<V, K> {"), (row, swapped)]),
        insert,
        &["62_u16", "63_u8"],
    );
}

/// `K`, `V` and `T` mean nothing as letters: the parameters of `impl Pair<V, K>` are the receiver's arguments in order.
#[test]
fn type_parameters_are_bound_by_position() {
    for (first, second) in [
        ("V", "K"),
        ("K", "V"),
        ("T", "U"),
        ("U", "T"),
        ("Left", "Right"),
    ] {
        let source = r#"
struct Pair<A1, B2> {
    first: A1,
    second: B2,
}

impl<A1, B2> Pair<A1, B2> {
    fn set(self, first: A1, second: B2) {
        self.first = first
        self.second = second
    }
}

fn f(pair: Pair<u8, i16>) {
    let mut pair = pair
    pair.set(41, 42)
}
"#
        .replace("A1", first)
        .replace("B2", second);
        assert_widths(&source, &["41_u8", "42_i16"]);
    }
}

/// A program's own type is not std's type of the same name: its own `get(i64) -> i64` decides, not std's `get(usize)`.
fn own_type_with_get(name: &str) -> String {
    r#"
struct NAME<T> {
    item: T,
}

impl<T> NAME<T> {
    fn get(self, extra: i64) -> i64 {
        extra + 1
    }
}

fn main() {
    let own: NAME<u8> = NAME { item: 3 }
    let got = own.get(51)
    println("${got} ${own.item}")
}
"#
    .replace("NAME", name)
}

#[test]
fn a_method_of_the_programs_own_type_is_not_std_s() {
    for name in ["Vec", "List", "Shelf"] {
        assert_widths(&own_type_with_get(name), &["51_i64"]);
    }
    for name in ["List", "Shelf"] {
        assert_both_engines_print(&own_type_with_get(name), "52 3\n");
    }
}

/// The std methods whose names the inference used to list, on receivers of every width, in both engines.
#[test]
fn std_methods_print_the_same_in_both_engines() {
    assert_both_engines_print(
        r#"
use std::collections::HashMap

fn main() {
    let byte: u8 = 250
    let small: i16 = -7
    println("${byte.wrapping_add(10)} ${byte.saturating_add(10)} ${byte.checked_add(10).unwrap_or(1)} ${byte.clamp(3, 9)}")
    println("${small.rem_euclid(4)} ${small.abs()} ${small.signum()} ${small.max(-3)} ${small.pow(2)}")
    let list: Vec<u8> = [1, 2, 3]
    println("${list.get(1).copied().unwrap_or(9)} ${list.get(5).copied().unwrap_or(9)} ${list.last().copied().unwrap_or(9)}")
    let mut ages: HashMap<string, u16> = HashMap::new()
    ages.insert("ann", 40000)
    println("${ages.get("ann").copied().unwrap_or(1)} ${ages.get("bob").copied().unwrap_or(65535)}")
}
"#,
        "4 255 1 9\n1 7 -1 -3 49\n2 9 3\n40000 65535\n",
    );
}
