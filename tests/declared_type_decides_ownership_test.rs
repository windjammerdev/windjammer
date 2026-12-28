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

//! What a type owns and hands out is decided by what it declares, never by how its name is spelled. Each program below names
//! its own type `Box` or writes std's by its path, is compiled and run, and prints the same as when interpreted.

#[path = "common/scratch.rs"]
mod scratch;
use scratch::Scratch;
use std::process::Command;
use windjammer::parser::{Item, Type};

const WJ: &str = env!("CARGO_BIN_EXE_wj");

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).replace("\r\n", "\n")
}

/// `src` passes `wj check`, and prints `expected` both compiled and interpreted.
fn agree(name: &str, src: &str, expected: &str) {
    let dir = Scratch::new(&format!("declown-{name}"));
    let (wj, out, bin) = (
        dir.join("main.wj"),
        dir.join("out"),
        dir.join(format!("main_bin{}", std::env::consts::EXE_SUFFIX)),
    );
    std::fs::write(&wj, src).unwrap();
    let check = Command::new(WJ)
        .arg("check")
        .arg(&wj)
        .current_dir(dir.path())
        .output()
        .unwrap();
    assert!(
        check.status.success(),
        "{name}: wj check: {}{}",
        text(&check.stdout),
        text(&check.stderr)
    );
    let build = Command::new(WJ)
        .args(["build", "--no-cargo", "--no-lint", "-o"])
        .arg(&out)
        .arg(&wj)
        .current_dir(dir.path())
        .output()
        .unwrap();
    assert!(
        build.status.success(),
        "{name}: wj build: {}{}",
        text(&build.stdout),
        text(&build.stderr)
    );
    let rustc = Command::new("rustc")
        .args(["--edition", "2021", "-A", "warnings", "-o"])
        .arg(&bin)
        .arg(out.join("main.rs"))
        .output()
        .unwrap();
    assert!(
        rustc.status.success(),
        "{name}: rustc: {}",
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
        .args(["run", "--interpret", "--no-lint"])
        .arg(&wj)
        .output()
        .unwrap();
    assert_eq!(
        text(&interpreted.stdout),
        expected,
        "{name}: interpreted output {}",
        text(&interpreted.stderr)
    );
}

/// A program whose own generic type `name<T>` declares a `tick` that only reads, holding a value whose `tick` writes.
fn own_owner(name: &str) -> String {
    r#"struct Lamp { on: bool }
impl Lamp {
    fn tick(self) { self.on = !self.on }
}
struct Tag<T> { value: T }
struct OWNER<T> { inner: T, label: string }
impl OWNER<T> {
    fn tick(self) -> int { self.label.len() as int }
}
struct Shelf { held: Vec<OWNER<Lamp>>, tag: Tag<int> }
impl Shelf {
    fn total(self) -> int {
        let mut n = 0
        for b in self.held {
            n = n + b.tick()
        }
        n + self.tag.value
    }
}
fn main() {
    let s = Shelf { held: [OWNER { inner: Lamp { on: false }, label: "abc" }], tag: Tag { value: 4 } }
    println("${s.total()}")
}
"#
    .replace("OWNER", name)
}

/// The type's own method answers, so the loop reads: `s` needs no `mut`, whatever the type is called.
#[test]
fn a_program_type_named_like_a_std_owner_answers_for_itself() {
    agree("crate", &own_owner("Crate"), "7\n");
    agree("box", &own_owner("Box"), "7\n");
}

/// `Box` declares no `tick`, so the call reaches what the box holds, and that one writes.
#[test]
fn a_std_box_hands_the_call_to_what_it_holds() {
    agree(
        "stdbox",
        r#"trait Step { fn step(self) }
struct Up { n: int }
impl Step for Up {
    fn step(self) { self.n = self.n + 1; println("${self.n}") }
}
struct World { steps: Vec<Box<dyn Step>> }
impl World {
    fn run(self) {
        for s in mut self.steps {
            s.step()
        }
    }
}
fn main() {
    let mut w = World { steps: [Box::new(Up { n: 1 }), Box::new(Up { n: 5 })] }
    w.run()
    w.run()
}
"#,
        "2\n6\n3\n7\n",
    );
}

/// The one owner of a trait object is passed by value however its type is written, so the caller's `Box::new(..)` coerces.
#[test]
fn a_boxed_trait_object_is_passed_by_value_however_it_is_written() {
    for written in ["Box", "std::boxed::Box"] {
        agree(
            "dyn-box",
            &format!(
                "trait Shape {{ fn area(self) -> int }}\nstruct Sq {{ s: int }}\nimpl Shape for Sq {{ fn area(self) -> int {{ self.s * self.s }} }}\nfn show(s: {written}<dyn Shape>) -> int {{ s.area() }}\nfn main() {{ println(\"${{show(Box::new(Sq {{ s: 3 }}))}}\") }}\n"
            ),
            "9\n",
        );
    }
}

/// `Rc` shares its value and declares no `deref_mut`: a parameter that only reads it borrows, so it can be passed twice.
#[test]
fn a_shared_trait_object_can_be_passed_twice() {
    agree(
        "dyn-rc",
        r#"use std::rc::Rc
trait Shape { fn area(self) -> int }
struct Sq { s: int }
impl Shape for Sq { fn area(self) -> int { self.s * self.s } }
fn show(s: Rc<dyn Shape>) -> int { s.area() }
fn twice(s: Rc<dyn Shape>) -> int { show(s) + show(s) }
fn main() {
    let r: Rc<dyn Shape> = Rc::new(Sq { s: 3 })
    println("${show(r)} ${show(r)} ${twice(r)}")
}
"#,
        "9 9 18\n",
    );
}

/// The parser has one spelling for a list, so no pass needs to look for a type called `Vec`.
#[test]
fn a_list_type_has_one_form() {
    let src = "struct S { a: Vec<int>, b: [int], c: Vec<Vec<string>>, d: Option<Vec<int>> }\nextern fn f(v: Vec<u8>)\n";
    let tokens = windjammer::lexer::Lexer::new(src).tokenize_with_locations();
    let mut parser = windjammer::parser::Parser::new(tokens);
    let program = parser.parse().expect("parses");
    let mut types: Vec<Type> = Vec::new();
    for item in &program.items {
        match item {
            Item::Struct { decl, .. } => {
                types.extend(decl.fields.iter().map(|f| f.field_type.clone()))
            }
            Item::Function { decl, .. } => {
                types.extend(decl.parameters.iter().map(|p| p.type_.clone()))
            }
            _ => {}
        }
    }
    assert_eq!(types.len(), 5);
    assert!(!format!("{types:?}").contains("\"Vec\""), "{types:?}");
    assert!(
        types
            .iter()
            .all(|t| matches!(t, Type::Vec(_) | Type::Option(_))),
        "{types:?}"
    );
}
