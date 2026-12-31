//! A text formal is written `impl Into<String>` only where each use of it converts. A method that
//! puts the formal in a list, a tuple or an enum variant's payload takes `String`: the generated
//! Rust used to hold the unconverted value there (E0308).
//!
//! Two packages, `app` over `kinds`, run under both loops: the interpreter's results are what the
//! compiled tests have to give, and a wrong expectation fails in both.

use std::path::Path;
use std::process::{Command, Output};

const WJ: &str = env!("CARGO_BIN_EXE_wj");

fn text(o: &Output) -> String {
    format!(
        "status {:?}\n--- stdout\n{}\n--- stderr\n{}",
        o.status.code(),
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

fn write(path: &Path, body: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, body).unwrap();
}

fn wj(dir: &Path, args: &[&str]) -> Output {
    Command::new(WJ)
        .args(args)
        .current_dir(dir)
        .env_remove("WJ_CAPS")
        .env_remove("WJ_AGENT")
        .output()
        .unwrap()
}

const KINDS: &str = "pub enum Value {
    Text(string),
    Number(i64),
    Pair(string, i64),
    Named { label: string, count: i64 },
}

pub struct Tag {
    pub text: string,
}

pub fn size(values: Vec<Value>) -> i64 {
    let mut n: i64 = 0
    for v in values {
        match v {
            Value::Text(s) => { n = n + s.len() as i64 }
            Value::Number(k) => { n = n + k }
            Value::Pair(s, k) => { n = n + s.len() as i64 * k }
            Value::Named { label, count } => { n = n + label.len() as i64 * count }
        }
    }
    n
}
";

/// One method per place a text formal can go.
const TABLE: &str = "use kinds::value::{Value, Tag, size}

pub enum Local {
    Text(string),
    Number(i64),
}

pub fn local_size(values: Vec<Local>) -> i64 {
    let mut n: i64 = 0
    for v in values {
        match v {
            Local::Text(s) => { n = n + s.len() as i64 }
            Local::Number(k) => { n = n + k }
        }
    }
    n
}

pub struct Row { pub cells: Vec<Value> }
pub struct Locals { pub cells: Vec<Local> }
pub struct Names { pub all: Vec<string> }
pub struct Scored { pub pair: (string, i64) }
pub struct One { pub name: string }

pub struct Table { pub width: i64 }

impl Table {
    pub fn query(self, values: Vec<Value>) -> Row {
        Row { cells: values }
    }
    pub fn local_variant(self, s: string) -> Locals {
        Locals { cells: [Local::Text(s)] }
    }
    pub fn variant(self, s: string) -> Row {
        Row { cells: [Value::Text(s)] }
    }
    pub fn variant_argument(self, s: string) -> Row {
        self.query([Value::Text(s)])
    }
    pub fn variant_argument_of_function(self, s: string) -> i64 {
        size([Value::Text(s)])
    }
    pub fn variant_of_two(self, s: string) -> Row {
        Row { cells: [Value::Pair(s, 3), Value::Number(self.width)] }
    }
    pub fn variant_with_names(self, s: string) -> Row {
        Row { cells: [Value::Named { label: s, count: 2 }] }
    }
    pub fn variant_in_a_let(self, s: string) -> Row {
        let cells = [Value::Text(s)]
        Row { cells: cells }
    }
    pub fn variant_in_a_branch(self, s: string) -> Row {
        if self.width > 0 { Row { cells: [Value::Text(s)] } } else { Row { cells: [] } }
    }
    pub fn element(self, s: string) -> Names {
        Names { all: [s] }
    }
    pub fn tuple(self, s: string) -> Scored {
        Scored { pair: (s, 1) }
    }
    pub fn joined(self, s: string) -> One {
        One { name: s + \"!\" }
    }
    pub fn printed(self, s: string) -> One {
        println!(\"{}\", s)
        One { name: s }
    }
    pub fn field(self, s: string) -> One {
        One { name: s }
    }
    pub fn field_of_dependency(self, s: string) -> Tag {
        Tag { text: s }
    }
}
";

const TESTS: &str = "use std::test
use kinds::value::size
use crate::table::{Table, local_size}

@test
fn literals_reach_the_payloads() {
    let t = Table { width: 5 }
    assert_eq(size(t.variant(\"ab\").cells), 2)
    assert_eq(size(t.variant_argument(\"abc\").cells), 3)
    assert_eq(t.variant_argument_of_function(\"abcd\"), 4)
    assert_eq(size(t.variant_of_two(\"ab\").cells), 11)
    assert_eq(size(t.variant_with_names(\"ab\").cells), 4)
    assert_eq(size(t.variant_in_a_let(\"ab\").cells), 2)
    assert_eq(size(t.variant_in_a_branch(\"abc\").cells), 3)
    assert_eq(t.element(\"x\").all[0], \"x\")
    assert_eq(t.tuple(\"y\").pair.0, \"y\")
    assert_eq(t.joined(\"z\").name, \"z!\")
    assert_eq(t.printed(\"p\").name, \"p\")
}

@test
fn owned_text_reaches_the_payloads() {
    let t = Table { width: 5 }
    let name: string = \"n${t.width}\"
    assert_eq(size(t.variant(name).cells), 2)
    let other: string = \"m${t.width}${t.width}\"
    assert_eq(size(t.variant_of_two(other.clone()).cells), 14)
    assert_eq(size(t.variant_argument(other).cells), 3)
}

@test
fn a_local_enum_and_plain_fields() {
    let t = Table { width: 5 }
    assert_eq(local_size(t.local_variant(\"abc\").cells), 3)
    assert_eq(t.field(\"f\").name, \"f\")
    assert_eq(t.field_of_dependency(\"d\").text, \"d\")
}
";

fn packages(root: &Path) -> std::path::PathBuf {
    let kinds = root.join("kinds");
    write(
        &kinds.join("wj.toml"),
        "[package]\nname = \"kinds\"\nversion = \"0.1.0\"\n\n[lib]\n",
    );
    write(&kinds.join("src/mod.wj"), "pub mod value\n");
    write(&kinds.join("src/value.wj"), KINDS);
    let app = root.join("app");
    write(
        &app.join("wj.toml"),
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n[lib]\n\n[dependencies]\nkinds = { path = \"../kinds\" }\n",
    );
    write(&app.join("src/mod.wj"), "pub mod table\n");
    write(&app.join("src/table.wj"), TABLE);
    write(&app.join("tests/table_test.wj"), TESTS);
    app
}

#[test]
fn payloads_of_text_formals_run_compiled_as_interpreted() {
    let tmp = tempfile::TempDir::new().unwrap();
    let app = packages(tmp.path());
    let loops = ["--interpret", "--compiled"];
    for mode in loops {
        let o = wj(&app, &["test", mode, "tests"]);
        let out = text(&o);
        assert!(
            o.status.success() && out.contains("3 passed"),
            "{mode}\n{out}"
        );
    }
    let test = app.join("tests/table_test.wj");
    let wrong = TESTS.replace("(\"ab\").cells), 11)", "(\"ab\").cells), 12)");
    assert_ne!(wrong, TESTS);
    write(&test, &wrong);
    for mode in loops {
        let o = wj(&app, &["test", mode, "tests"]);
        let out = text(&o);
        assert!(
            !o.status.success() && out.contains("literals_reach_the_payloads"),
            "{mode}\n{out}"
        );
        assert!(!out.contains("E0308"), "{mode}\n{out}");
    }
}

/// The formal of `method` in the generated Rust.
fn formal<'a>(rust: &'a str, method: &str) -> &'a str {
    let head = format!("pub fn {method}(&self, s: ");
    let at = rust
        .find(&head)
        .unwrap_or_else(|| panic!("no `{head}` in\n{rust}"))
        + head.len();
    &rust[at..at + rust[at..].find(") ->").unwrap()]
}

#[test]
fn only_a_formal_whose_uses_all_convert_is_widened() {
    let tmp = tempfile::TempDir::new().unwrap();
    let app = packages(tmp.path());
    let o = wj(
        &app,
        &[
            "build",
            "src",
            "-o",
            "gen",
            "--library",
            "--module-file",
            "--no-cargo",
            "--no-lint",
        ],
    );
    assert!(o.status.success(), "{}", text(&o));
    let rust = std::fs::read_to_string(app.join("gen/table.rs")).unwrap();
    for method in ["field", "field_of_dependency"] {
        assert_eq!(
            formal(&rust, method),
            "impl Into<String>",
            "{method}\n{rust}"
        );
    }
    for method in [
        "local_variant",
        "variant",
        "variant_argument",
        "variant_argument_of_function",
        "variant_of_two",
        "variant_with_names",
        "variant_in_a_let",
        "variant_in_a_branch",
        "element",
        "tuple",
        "joined",
        "printed",
    ] {
        assert_eq!(formal(&rust, method), "String", "{method}\n{rust}");
    }
}
