//! A program's own `trait Display`, `trait Drop` or `trait Add` is a trait like any other: its methods, its impls, bounds
//! on it and types that implement it mean what the program declares, and the program still copies, compares and prints its
//! values as before. Which trait a name means is read from the declarations and imports in scope, so a module that uses
//! std's trait of the same name keeps std's.
//!
//! Before, the compiler went by the name: it derived, imported, borrowed and dropped for std's trait, and most of these
//! programs did not compile (WJ0099) or ran a destructor that the program does not have.

use std::path::Path;
use std::process::{Command, Stdio};
use windjammer::parser::DerivableTrait;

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

/// A trait called `name`: a required and a default method, a supertrait of another, a bound of a function, a struct and an
/// impl, implemented for a type that is copied and for one that is not, both compared as every value is.
fn program(name: &str) -> String {
    r#"trait NAME {
    fn label(&self) -> string
    fn twice(&self) -> string {
        "twice"
    }
}

trait Loud: NAME {
    fn shout(&self) -> string
}

struct Point {
    x: int,
}

struct Item {
    n: int,
    name: string,
}

struct Holder<T: NAME> {
    item: T,
}

impl<T: NAME> Holder<T> {
    fn show(self) -> string {
        self.item.label()
    }
}

impl NAME for Point {
    fn label(self) -> string {
        "point ${self.x}"
    }
}

impl Loud for Point {
    fn shout(self) -> string {
        "loud ${self.label()}"
    }
}

impl NAME for Item {
    fn label(self) -> string {
        "${self.name} ${self.n}"
    }
    fn twice(self) -> string {
        "${self.label()} ${self.label()}"
    }
}

fn tell<T: NAME>(x: T) -> string {
    x.label()
}

fn main() {
    let a = Point { x: 1 }
    let b = a
    println("${a == b} ${a.label()} ${b.shout()} ${a.twice()}")
    let i = Item { n: 3, name: "i" }
    println("${i.label()} ${i.twice()} ${i == Item { n: 3, name: "j" }}")
    println(tell(i))
    println(Holder { item: a }.show())
    println(tell(b))
}
"#
    .replace("NAME", name)
}

const PROGRAM_PRINTS: &str =
    "true point 1 loud point 1 twice\ni 3 i 3 i 3 false\ni 3\npoint 1\npoint 1";

/// Every name in the compiler's list of built-in traits, in groups that are tested side by side.
const DERIVED: &[&str] = &[
    "Debug",
    "Clone",
    "Copy",
    "PartialEq",
    "Eq",
    "PartialOrd",
    "Ord",
    "Hash",
    "Default",
];
const ARITHMETIC: &[&str] = &["Neg", "Not", "Add", "Sub", "Mul", "Div", "Rem"];
const BITS: &[&str] = &["BitAnd", "BitOr", "BitXor", "Shl", "Shr"];
const ASSIGNING: &[&str] = &[
    "AddAssign",
    "SubAssign",
    "MulAssign",
    "DivAssign",
    "RemAssign",
];
const ASSIGNING_BITS: &[&str] = &[
    "BitAndAssign",
    "BitOrAssign",
    "BitXorAssign",
    "ShlAssign",
    "ShrAssign",
];
const CONVERSIONS: &[&str] = &[
    "From", "Into", "TryFrom", "TryInto", "AsRef", "Deref", "DerefMut", "IndexMut",
];
const ITERATION: &[&str] = &["Iterator", "IntoIterator", "DoubleEndedIterator", "Extend"];
const OTHERS: &[&str] = &[
    "Display",
    "Drop",
    "Serialize",
    "Deserialize",
    "Hasher",
    "Read",
    "Write",
];

fn each_is_its_own(names: &[&str]) {
    for name in names {
        both_print(&program(name), PROGRAM_PRINTS);
    }
}

#[test]
fn own_traits_called_like_the_derived_ones() {
    each_is_its_own(DERIVED);
}

#[test]
fn own_traits_called_like_the_arithmetic_operators() {
    each_is_its_own(ARITHMETIC);
}

#[test]
fn own_traits_called_like_the_bit_operators() {
    each_is_its_own(BITS);
}

#[test]
fn own_traits_called_like_the_assigning_operators() {
    each_is_its_own(ASSIGNING);
}

#[test]
fn own_traits_called_like_the_assigning_bit_operators() {
    each_is_its_own(ASSIGNING_BITS);
}

#[test]
fn own_traits_called_like_the_conversions() {
    each_is_its_own(CONVERSIONS);
}

#[test]
fn own_traits_called_like_those_of_iteration() {
    each_is_its_own(ITERATION);
}

#[test]
fn own_traits_called_display_drop_serialize_or_write() {
    each_is_its_own(OTHERS);
}

/// A trait added to the compiler's list is a trait to test here.
#[test]
fn every_built_in_trait_has_its_program() {
    let groups = [
        DERIVED,
        ARITHMETIC,
        BITS,
        ASSIGNING,
        ASSIGNING_BITS,
        CONVERSIONS,
        ITERATION,
        OTHERS,
    ];
    let mut tested = groups.concat();
    let mut listed: Vec<&str> = DerivableTrait::ALL.iter().map(|t| t.name()).collect();
    tested.sort();
    listed.sort();
    assert_eq!(tested, listed);
}

const LAMP: &str = r#"
struct Lamp {
    n: int,
}

impl Drop for Lamp {
    fn drop(self) {
        println("lamp ${self.n} out")
    }
}

fn main() {
    {
        let l = Lamp { n: 1 }
        println("lamp ${l.n} on")
    }
    println("end")
}
"#;

/// One line decides: with `trait Drop` declared, `impl Drop` is an impl of it and no destructor.
#[test]
fn the_declaration_decides_whether_drop_is_a_destructor() {
    both_print(LAMP, "lamp 1 on\nlamp 1 out\nend");
    both_print(
        &format!("trait Drop {{\n    fn drop(&self)\n}}\n{LAMP}"),
        "lamp 1 on\nend",
    );
}

/// The method of an own trait may be called like that of std's, and is the one a bound on the own trait gives.
#[test]
fn an_own_method_called_like_the_built_in_one() {
    for (name, method) in [
        ("Hash", "hash"),
        ("Display", "fmt"),
        ("Drop", "drop"),
        ("Neg", "neg"),
        ("Iterator", "next"),
    ] {
        both_print(
            &format!(
                "trait {name} {{\n    fn {method}(&self) -> string\n}}\n\nstruct Item {{\n    n: int,\n    name: string,\n}}\n\nimpl {name} for Item {{\n    fn {method}(self) -> string {{\n        \"own ${{self.name}} ${{self.n}}\"\n    }}\n}}\n\nfn tell<T: {name}>(x: T) -> string {{\n    x.{method}()\n}}\n\nfn main() {{\n    let a = Item {{ n: 3, name: \"a\" }}\n    println(a.{method}())\n    println(a.{method}())\n    println(tell(a))\n}}\n"
            ),
            "own a 3\nown a 3\nown a 3",
        );
    }
}

/// What the compiler adds by itself is about std's traits, whatever the program calls its own: the bounds that `${x}` and
/// `a + b` ask for, `==` on a type with an own `PartialEq`, JSON of a type with an own `Serialize`, text of a type with an
/// own `Display` and a `to_string`, `<` of a derived order.
#[test]
fn what_the_compiler_infers_is_about_stds_traits() {
    both_print(
        r#"trait Display {
    fn show(&self) -> string
}

trait Add {
    fn add(&self, more: int) -> int
}

struct Tag {
    n: int,
}

impl Display for Tag {
    fn show(self) -> string {
        "show ${self.n}"
    }
}

impl Add for Tag {
    fn add(self, more: int) -> int {
        self.n + more
    }
}

impl Tag {
    fn to_string(self) -> string {
        "Tag#${self.n}"
    }
}

fn text<T>(x: T) -> string {
    "<${x}>"
}

fn total<T>(a: T, b: T) -> T {
    a + b
}

fn main() {
    let t = Tag { n: 2 }
    println("${text(4)} ${total(1, 2)} ${t.show()} ${t.add(5)} ${t}")
}
"#,
        "<4> 3 show 2 7 Tag#2",
    );
    both_print(
        r#"use std::json

trait Serialize {
    fn pack(&self) -> string
}

trait PartialEq {
    fn close(&self, other: Pen) -> bool
}

trait PartialOrd {
    fn rank(&self) -> int
}

struct Pen {
    n: int,
    name: string,
}

@derive(PartialOrd)
struct Spot {
    x: int,
}

impl Serialize for Pen {
    fn pack(self) -> string {
        "pack ${self.n}"
    }
}

impl PartialEq for Pen {
    fn close(self, other: Pen) -> bool {
        self.n - other.n < 3
    }
}

impl PartialOrd for Spot {
    fn rank(self) -> int {
        self.x * 10
    }
}

fn main() {
    let p = Pen { n: 3, name: "p" }
    let q = Pen { n: 2, name: "q" }
    println("${p == q} ${p.close(q)} ${p.pack()} ${Spot { x: 1 } < Spot { x: 2 }} ${Spot { x: 1 }.rank()}")
    match json::to_string(p) {
        Ok(s) => println(s),
        Err(e) => println("bad ${e}"),
    }
}
"#,
        "false true pack 3 true 10\n{\"n\":3,\"name\":\"p\"}",
    );
}

/// `use std::ops::Add as Plus`: the import decides, not the spelling.
#[test]
fn a_renamed_operator_and_destructor_are_still_stds() {
    both_print(
        r#"use std::ops::Add as Plus
use std::ops::Drop as Closing

struct Sum {
    n: int,
}

impl Plus for Sum {
    type Output = Sum
    fn add(self, other: Sum) -> Sum {
        Sum { n: self.n + other.n }
    }
}

struct Door {
    n: int,
}

impl Closing for Door {
    fn drop(self) {
        println("door ${self.n} shut")
    }
}

fn main() {
    let s = Sum { n: 3 } + Sum { n: 4 }
    let d = Door { n: s.n }
    println("${d.n}")
}
"#,
        "7\ndoor 7 shut",
    );
}

/// An inline module's `trait Drop` is not the one of the file around it.
#[test]
fn an_inline_module_has_its_own_and_the_file_has_stds() {
    both_print(
        r#"mod doors {
    pub trait Drop {
        fn left(&self) -> int
    }

    pub struct Gate {
        pub n: int,
    }

    impl Drop for Gate {
        fn left(self) -> int {
            self.n
        }
    }

    pub fn left_of(g: Gate) -> int {
        g.left()
    }
}

struct Door {
    n: int,
}

impl Drop for Door {
    fn drop(self) {
        println("door ${self.n} shut")
    }
}

fn main() {
    let d = Door { n: doors::left_of(doors::Gate { n: 6 }) }
    println("${d.n}")
}
"#,
        "6\ndoor 6 shut",
    );
}

/// One module declares `Display`, `Drop` and `Add`, another uses std's, a third imports the declared ones.
#[test]
fn each_module_of_a_package_means_the_trait_in_its_scope() {
    let shapes = r#"pub trait Display {
    fn show(&self) -> string
}

pub trait Drop {
    fn left(&self) -> int
}

pub trait Add {
    fn add(&self, more: int) -> int
}

pub struct Dot {
    pub n: int,
}

impl Display for Dot {
    fn show(self) -> string {
        "dot ${self.n}"
    }
}

impl Drop for Dot {
    fn left(self) -> int {
        self.n - 1
    }
}

impl Add for Dot {
    fn add(self, more: int) -> int {
        self.n + more
    }
}

pub fn framed<T: Display>(x: T) -> string {
    "[${x.show()}]"
}
"#;
    let labels = r#"use std::fmt::Display
use std::ops::Add

pub struct Tag {
    pub n: int,
}

impl Tag {
    pub fn to_string(self) -> string {
        "tag ${self.n}"
    }
}

impl Add for Tag {
    type Output = Tag
    fn add(self, other: Tag) -> Tag {
        Tag { n: self.n + other.n }
    }
}

pub struct Lamp {
    pub n: int,
}

impl Drop for Lamp {
    fn drop(self) {
        println("lamp ${self.n} out")
    }
}

pub fn quoted<T: Display>(x: T) -> string {
    "'${x}'"
}
"#;
    let main = r#"mod shapes
mod labels

use shapes::{Display, Drop, Add, Dot, framed}
use labels::{Tag, Lamp, quoted}

struct Gate {
    n: int,
}

impl Display for Gate {
    fn show(self) -> string {
        "gate ${self.n}"
    }
}

impl Drop for Gate {
    fn left(self) -> int {
        self.n
    }
}

fn main() {
    let d = Dot { n: 2 }
    let g = Gate { n: 7 }
    let sum = Tag { n: 4 } + Tag { n: 5 }
    println("${d.show()} ${d.left()} ${d.add(1)} ${g.show()} ${g.left()} ${framed(g)}")
    println("${quoted(5)} ${quoted("x")} ${quoted(sum)}")
    {
        let l = Lamp { n: 1 }
        println("lamp ${l.n} on")
    }
    println("end")
}
"#;
    let files = [
        (
            "wj.toml",
            "[package]\nname = \"scopes\"\nversion = \"0.1.0\"\n",
        ),
        ("src/shapes.wj", shapes),
        ("src/labels.wj", labels),
        ("src/main.wj", main),
    ];
    files_print(
        &files,
        "src/main.wj",
        "dot 2 1 3 gate 7 7 [gate 7]\n'5' 'x' 'tag 9'\nlamp 1 on\nlamp 1 out\nend",
    );
}

/// A type with an own `Display` has no text form of its own: `wj check` says so before a build does.
#[test]
fn an_own_display_gives_no_text_form() {
    let codes = |src: &str| -> Vec<String> {
        let checked = windjammer::check::check_sources(
            Path::new("."),
            &[("main.wj".to_string(), src.to_string())],
        );
        checked
            .iter()
            .filter(|d| d.is_error())
            .map(|d| d.code.to_string())
            .collect()
    };
    let own = "trait Display {\n    fn show(&self) -> string\n}\n\nstruct Tag {\n    n: int,\n}\n\nimpl Display for Tag {\n    fn show(self) -> string {\n        \"tag\"\n    }\n}\n\nfn main() {\n    let t = Tag { n: 1 }\n    println(\"${SHOWN}\")\n}\n";
    assert_eq!(codes(&own.replace("SHOWN", "t")), ["WJ0017"]);
    assert_eq!(codes(&own.replace("SHOWN", "t.show()")), [""; 0]);
}
