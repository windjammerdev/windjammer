#![cfg(any(
    not(any(
        feature = "parser_tests",
        feature = "analyzer_tests",
        feature = "codegen_tests",
        feature = "interpreter_tests",
        feature = "conformance_tests",
        feature = "integration_tests",
    )),
    feature = "interpreter_tests",
    feature = "codegen_tests",
))]

//! A bare name in a `match` pattern is a value test when the name is declared `const`, and a fresh
//! binding otherwise. The declaration decides, never the spelling. The interpreter bound every bare
//! name, so `LIMIT => ..` matched anything; compiled code (rustc) compares. Both engines must agree.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};
use tempfile::TempDir;

const WJ: &str = env!("CARGO_BIN_EXE_wj");

fn write(dir: &Path, name: &str, content: &str) {
    let p = dir.join(name);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, content).unwrap();
}

fn project(files: &[(&str, &str)]) -> TempDir {
    let d = TempDir::new().unwrap();
    write(
        d.path(),
        "wj.toml",
        "[package]\nname = \"r\"\nversion = \"0.1.0\"\n",
    );
    for (n, c) in files {
        write(d.path(), n, c);
    }
    d
}

fn interpreted(d: &Path, engine: Option<&str>) -> String {
    let mut c = Command::new(WJ);
    c.args(["run", "--interpret", "--no-lint"]);
    if let Some(e) = engine {
        c.args(["--engine", e]);
    }
    let o: Output = c
        .arg(d.join("src/main.wj"))
        .current_dir(d)
        .output()
        .expect("wj run --interpret");
    assert!(
        o.status.success(),
        "interpreted run failed:\n{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    );
    String::from_utf8_lossy(&o.stdout).to_string()
}

fn compiled(d: &Path) -> String {
    let out = d.join("build");
    let b = Command::new(WJ)
        .args(["build", ".", "--no-lint", "-o"])
        .arg(&out)
        .current_dir(d)
        .output()
        .expect("wj build");
    assert!(
        b.status.success(),
        "compiled build failed:\n{}{}",
        String::from_utf8_lossy(&b.stdout),
        String::from_utf8_lossy(&b.stderr)
    );
    let r = Command::new("cargo")
        .current_dir(&out)
        .args(["run", "--quiet"])
        .output()
        .expect("cargo run");
    assert!(
        r.status.success(),
        "compiled run failed:\n{}",
        String::from_utf8_lossy(&r.stderr)
    );
    String::from_utf8_lossy(&r.stdout).to_string()
}

/// Run on every interpreter engine and compiled; all must print `want`.
fn agree(d: &Path, want: &str) {
    for engine in [None, Some("walker"), Some("resolved")] {
        assert_eq!(
            interpreted(d, engine),
            want,
            "interpreted (engine {engine:?})"
        );
    }
    assert_eq!(compiled(d), want, "compiled");
}

const LOCAL: &str = r#"
const LIMIT: int = 3

fn classify(x: int) {
    match x {
        LIMIT => println("limit"),
        _ => println("other"),
    }
}

fn classify_opt(o: Option<int>) {
    match o {
        Some(LIMIT) => println("some-limit"),
        Some(_) => println("some-other"),
        None => println("none"),
    }
}

fn classify_pair(p: (int, int)) {
    match p {
        (LIMIT, 1) => println("pair-limit"),
        _ => println("pair-other"),
    }
}

fn main() {
    classify(3)
    classify(5)
    classify_opt(Some(3))
    classify_opt(Some(4))
    classify_opt(None)
    classify_pair((3, 1))
    classify_pair((3, 2))
}
"#;

#[test]
fn const_in_match_pattern_compares_by_value() {
    let d = project(&[("src/main.wj", LOCAL)]);
    agree(
        d.path(),
        "limit\nother\nsome-limit\nsome-other\nnone\npair-limit\npair-other\n",
    );
}

/// The control: a lowercase name that is not a const binds, whatever consts exist.
const CONTROL: &str = r#"
const LIMIT: int = 3

fn describe(x: int) {
    match x {
        limit => println("bound ${limit}"),
    }
}

fn main() {
    describe(3)
    describe(5)
}
"#;

#[test]
fn lowercase_name_still_binds() {
    let d = project(&[("src/main.wj", CONTROL)]);
    agree(d.path(), "bound 3\nbound 5\n");
}

/// The declaration decides, not the spelling: an upper-case name that is not a const binds.
const NOT_CONST: &str = r#"
fn describe(x: int) {
    match x {
        ANY => println("bound ${ANY}"),
    }
}

fn main() {
    describe(3)
    describe(5)
}
"#;

#[test]
fn uppercase_name_that_is_not_a_const_binds() {
    let d = project(&[("src/main.wj", NOT_CONST)]);
    // rustc warns (non_snake_case) but binds, as the interpreter must
    let want = "bound 3\nbound 5\n";
    for engine in [None, Some("walker"), Some("resolved")] {
        assert_eq!(
            interpreted(d.path(), engine),
            want,
            "interpreted (engine {engine:?})"
        );
    }
}

const LIMITS: &str = "pub const LIMIT: int = 3\npub const CAP: int = 10\n";

const CROSS: &str = r#"
use crate::limits::LIMIT

fn imported(x: int) {
    match x {
        LIMIT => println("imported-limit"),
        _ => println("imported-other"),
    }
}

fn by_path(x: int) {
    match x {
        crate::limits::CAP => println("path-cap"),
        _ => println("path-other"),
    }
}

fn main() {
    imported(3)
    imported(5)
    by_path(10)
    by_path(3)
}
"#;

/// Interpreted only: the compiled build of a package of several modules is pinned by the package-directory
/// build test (`bug_wj_build_package_dir_must_write_cargo_toml_test`).
#[test]
fn const_from_another_module_compares_by_value() {
    let d = project(&[("src/limits.wj", LIMITS), ("src/main.wj", CROSS)]);
    let want = "imported-limit\nimported-other\npath-cap\npath-other\n";
    for engine in [None, Some("walker"), Some("resolved")] {
        assert_eq!(
            interpreted(d.path(), engine),
            want,
            "interpreted (engine {engine:?})"
        );
    }
}

/// A const and an unrelated enum's unit variant share a name: the const in scope decides, so the
/// pattern compares by the const's value (rustc does the same: a variant is not in scope unqualified).
const COLLISION: &str = r#"
const EMPTY: int = 0

enum Slot {
    EMPTY,
    Full,
}

fn describe(x: int) {
    match x {
        EMPTY => println("empty"),
        _ => println("other"),
    }
}

fn slot(s: Slot) {
    match s {
        Slot::EMPTY => println("slot-empty"),
        Slot::Full => println("slot-full"),
    }
}

fn main() {
    describe(0)
    describe(1)
    slot(Slot::EMPTY)
    slot(Slot::Full)
}
"#;

/// Interpreted only: the Rust backend still qualifies the name as the variant (a separate defect).
#[test]
fn const_named_like_an_unrelated_variant_compares_by_value() {
    let d = project(&[("src/main.wj", COLLISION)]);
    let want = "empty\nother\nslot-empty\nslot-full\n";
    for engine in [None, Some("walker"), Some("resolved")] {
        assert_eq!(
            interpreted(d.path(), engine),
            want,
            "interpreted (engine {engine:?})"
        );
    }
}

/// The matched value is an enum that declares a variant of the const's name: the name is the variant,
/// so a `Slot` value matches `EMPTY` as the variant, whatever unrelated const `EMPTY` is in scope.
const VARIANT_WINS: &str = r#"
const EMPTY: int = 0

enum Slot {
    EMPTY,
    Full,
}

fn slot(s: Slot) {
    match s {
        EMPTY => println("slot-empty"),
        Full => println("slot-full"),
    }
}

fn main() {
    slot(Slot::EMPTY)
    slot(Slot::Full)
}
"#;

#[test]
fn enum_value_matches_its_own_variant_over_an_unrelated_const() {
    let d = project(&[("src/main.wj", VARIANT_WINS)]);
    let want = "slot-empty\nslot-full\n";
    for engine in [None, Some("walker"), Some("resolved")] {
        assert_eq!(
            interpreted(d.path(), engine),
            want,
            "interpreted (engine {engine:?})"
        );
    }
}

/// A genuine const pattern still compares by value when an enum with a same-named variant exists.
const CONST_STILL_MATCHES: &str = r#"
const EMPTY: int = 0

enum Slot {
    EMPTY,
    Full,
}

fn describe(x: int) {
    match x {
        EMPTY => println("empty"),
        _ => println("other"),
    }
}

fn main() {
    describe(0)
    describe(7)
}
"#;

#[test]
fn genuine_const_pattern_still_compares_by_value() {
    let d = project(&[("src/main.wj", CONST_STILL_MATCHES)]);
    for engine in [None, Some("walker"), Some("resolved")] {
        assert_eq!(
            interpreted(d.path(), engine),
            "empty\nother\n",
            "interpreted (engine {engine:?})"
        );
    }
}
