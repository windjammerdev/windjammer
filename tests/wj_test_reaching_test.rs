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
))]

//! `wj test --reaching NAME`: only the tests whose reach (what they call or use, transitively) holds a definition
//! named NAME are listed and run, in a package whose tests live in `src/` and `tests/`, and `--list` and `--interpret`
//! select the same tests.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

const WJ: &str = env!("CARGO_BIN_EXE_wj");

fn wj(dir: &Path, args: &[&str]) -> (String, String, i32) {
    let o = Command::new(WJ)
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    (
        String::from_utf8_lossy(&o.stdout).to_string(),
        String::from_utf8_lossy(&o.stderr).to_string(),
        o.status.code().unwrap_or(-1),
    )
}

/// A package: shapes behind a trait, a constant used two calls deep, and tests in `src/` and in `tests/`.
fn package() -> TempDir {
    let tmp = TempDir::new().unwrap();
    let d = tmp.path();
    fs::create_dir_all(d.join("src")).unwrap();
    fs::create_dir_all(d.join("tests")).unwrap();
    fs::write(
        d.join("wj.toml"),
        "[package]\nname = \"shapes\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    fs::write(
        d.join("src/lib.wj"),
        r#"
pub trait Shape {
    fn area(self) -> int
}

pub struct Square {
    pub side: int,
}

impl Shape for Square {
    fn area(self) -> int {
        self.side * self.side
    }
}

pub const SCALE: int = 10

fn scale(x: int) -> int {
    x * SCALE
}

pub fn scaled_area(s: Square) -> int {
    scale(s.area())
}

pub fn perimeter(s: Square) -> int {
    4 * s.side
}

@test
fn test_perimeter() {
    assert_eq(perimeter(Square { side: 2 }), 8)
}
"#,
    )
    .unwrap();
    fs::write(
        d.join("tests/area_test.wj"),
        r#"
use shapes::{Square, Shape, scaled_area}

@test
fn test_area() {
    assert_eq(Square { side: 3 }.area(), 9)
}

@test
fn test_scaled_area() {
    assert_eq(scaled_area(Square { side: 1 }), 10)
}

@test
fn test_arithmetic() {
    assert_eq(1 + 1, 2)
}
"#,
    )
    .unwrap();
    tmp
}

/// Test names from `wj test --list --reaching NAME` (indented lines under each file header).
fn listed(dir: &Path, name: &str) -> BTreeSet<String> {
    let (out, err, code) = wj(dir, &["test", "--list", "--reaching", name]);
    assert_eq!(code, 0, "--list --reaching {name} failed: {err}");
    out.lines()
        .filter(|l| l.starts_with("    "))
        .map(|l| l.trim().to_string())
        .collect()
}

/// Test names the interpreter ran for `--reaching NAME` (`test <file>::<name> ... ok`), with the run's exit code.
fn interpreted(dir: &Path, name: &str) -> (BTreeSet<String>, i32, String) {
    let (out, err, code) = wj(dir, &["test", "--interpret", "--reaching", name]);
    let names = out
        .lines()
        .filter_map(|l| l.strip_prefix("test "))
        .filter_map(|l| {
            l.rsplit_once(" ... ")
                .map(|(n, _)| n.rsplit("::").next().unwrap_or(n).to_string())
        })
        .collect();
    (names, code, format!("{out}{err}"))
}

fn set(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|s| s.to_string()).collect()
}

#[test]
fn reaching_selects_by_what_each_test_reaches() {
    let pkg = package();
    let d = pkg.path();
    // the trait impl method: called directly (test_area), two calls deep (test_scaled_area), and by every test that
    // builds a Square, since a type reaches the methods of its trait impls
    assert_eq!(
        listed(d, "Square::area"),
        set(&["test_area", "test_scaled_area", "test_perimeter"])
    );
    // a constant used two calls deep
    assert_eq!(listed(d, "SCALE"), set(&["test_scaled_area"]));
    // a type: constructed by every test that builds a square, in either file
    assert_eq!(
        listed(d, "Square"),
        set(&["test_area", "test_scaled_area", "test_perimeter"])
    );
    // a function by its path under the package's name, or under `crate`
    assert_eq!(listed(d, "shapes::perimeter"), set(&["test_perimeter"]));
    assert_eq!(listed(d, "crate::perimeter"), set(&["test_perimeter"]));
}

#[test]
fn interpret_runs_exactly_the_listed_tests() {
    let pkg = package();
    let d = pkg.path();
    for name in ["Square::area", "SCALE", "shapes::perimeter"] {
        let (ran, code, text) = interpreted(d, name);
        assert_eq!(
            ran,
            listed(d, name),
            "--interpret --reaching {name} must run what --list shows\n{text}"
        );
        assert_eq!(code, 0, "{text}");
    }
    assert_eq!(interpreted(d, "SCALE").0, set(&["test_scaled_area"]));
}

#[test]
fn a_name_no_test_reaches_is_an_error_unless_empty_is_allowed() {
    let pkg = package();
    let d = pkg.path();
    let (out, err, code) = wj(d, &["test", "--interpret", "--reaching", "Circle"]);
    assert_eq!(code, 1, "{out}{err}");
    assert!(
        err.contains("none of the 4 discovered test(s) reaches \"Circle\""),
        "{err}"
    );

    let (out, err, code) = wj(
        d,
        &[
            "test",
            "--interpret",
            "--reaching",
            "Circle",
            "--allow-empty",
        ],
    );
    assert_eq!(code, 0, "{out}{err}");
    assert!(out.contains("No tests reach \"Circle\""), "{out}");
}

#[test]
fn reaching_does_not_combine_with_doc() {
    let pkg = package();
    let (_, err, code) = wj(pkg.path(), &["test", "--doc", "--reaching", "Square"]);
    assert_eq!(code, 2, "{err}");
    assert!(err.contains("--reaching"), "{err}");
}

/// A package with an operator impl of a generic trait (`impl Add<V> for V`): its method is named `V::add`.
fn vectors() -> TempDir {
    let tmp = TempDir::new().unwrap();
    let d = tmp.path();
    fs::create_dir_all(d.join("src")).unwrap();
    fs::write(
        d.join("wj.toml"),
        "[package]\nname = \"vectors\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    fs::write(
        d.join("src/lib.wj"),
        r#"
pub struct V {
    pub x: int,
}

impl Add<V> for V {
    fn add(self, o: V) -> V {
        V { x: self.x + o.x }
    }
}

@test
fn test_sum() {
    let c = V { x: 1 } + V { x: 2 }
    assert_eq(c.x, 3)
}

@test
fn test_plain() {
    assert_eq(2 + 2, 4)
}
"#,
    )
    .unwrap();
    tmp
}

#[test]
fn a_generic_trait_impl_method_is_reached_by_its_type() {
    let pkg = vectors();
    let d = pkg.path();
    assert_eq!(listed(d, "V::add"), set(&["test_sum"]));
    assert_eq!(listed(d, "vectors::V::add"), set(&["test_sum"]));
    let (ran, code, text) = interpreted(d, "V::add");
    assert_eq!(ran, set(&["test_sum"]), "{text}");
    assert_eq!(code, 0, "{text}");
}
