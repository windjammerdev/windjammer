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
//! A float field read through a struct is as wide as that struct's declaration says, wherever the struct is
//! declared. A field read in a method-call argument must not take another struct's width by sharing its name, and
//! one method-call chain has one width for receiver, argument and literal.
//!
//! Every fixture declares same-named `x` fields of DIFFERENT widths in different modules: `math::Vec3 { x: float }`
//! (f64, imported by `main`), `LocalV { x: f32 }` (declared in `main`) and `shapes::Sprite { x: f32 }` (a third
//! module `main` never imports). A lookup by the bare field name sees an f32 `x` it must not use for `lo.x`.

use std::fs;
use std::process::Command;
use tempfile::TempDir;

const MATH: &str = "pub struct Vec3 { pub x: float, pub y: float, pub z: float }\nimpl Vec3 {\n    pub fn new(x: float, y: float, z: float) -> Vec3 { Vec3 { x: x, y: y, z: z } }\n}\n";

/// A module `main` does not import: an f32 `x` that is nothing to do with `Vec3`.
const SHAPES: &str = "pub struct Sprite { pub x: f32, pub y: f32 }\n";

/// A struct declared in `main` itself, with an f32 `x`.
const LOCAL_V: &str = "pub struct LocalV { pub x: f32 }\n";

const BOX_WITHIN: &str = "fn box_within(lo: Vec3, hi: Vec3, c: Vec3, r: float) -> bool {\n    let dx = (lo.x - c.x).max(c.x - hi.x).max(0.0)\n    dx <= r\n}\n";

/// `v.x` is `LocalV`'s own f32: the declaration route must keep it f32.
const LOCAL_WITHIN: &str = "fn local_within(v: LocalV, r: f32) -> bool {\n    let ex = v.x.max(0.0)\n    ex <= r\n}\n";

/// Builds `src/math.wj` + `src/shapes.wj` + `src/main.wj` (no cargo) and returns the generated `main.rs`.
fn emitted_main(math: &str, main_body: &str) -> String {
    let d = TempDir::new().unwrap();
    let src = d.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("math.wj"), math).unwrap();
    fs::write(src.join("shapes.wj"), SHAPES).unwrap();
    fs::write(
        src.join("main.wj"),
        format!("use crate::math::Vec3\n\n{LOCAL_V}{main_body}\n{LOCAL_WITHIN}\nfn main() {{\n}}\n"),
    )
    .unwrap();
    let out = d.path().join("out");
    let o = Command::new(env!("CARGO_BIN_EXE_wj"))
        .args(["build", "src/main.wj", "-o"])
        .arg(&out)
        .arg("--no-cargo")
        .current_dir(d.path())
        .output()
        .unwrap();
    assert!(
        o.status.success(),
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    );
    let mut found = None;
    let mut stack = vec![out];
    while let Some(p) = stack.pop() {
        for e in fs::read_dir(&p).unwrap().flatten() {
            let path = e.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.file_name().is_some_and(|n| n == "main.rs") {
                found = Some(path);
            }
        }
    }
    fs::read_to_string(found.expect("main.rs emitted")).unwrap()
}

fn line_with<'a>(rs: &'a str, needle: &str) -> &'a str {
    rs.lines().find(|l| l.contains(needle)).unwrap_or_else(|| panic!("no line with `{needle}` in:\n{rs}"))
}

/// The `let dx` chain reads only `Vec3.x` (f64 by declaration): no f32 anywhere on it, and the `0.0` literal
/// takes the receiver's width. A name-only lookup that lands on `LocalV.x` / `Sprite.x` emits `0.0_f32` / `as f32`.
fn assert_all_f64(rs: &str) {
    let line = line_with(rs, "let dx");
    assert!(!line.contains("as f32"), "narrowing cast in `{line}`\n{rs}");
    assert!(!line.contains("_f32"), "f32 literal in `{line}`\n{rs}");
    assert!(line.contains("0.0_f64"), "literal not f64 in `{line}`\n{rs}");
    // Control: the local struct's own f32 `x` is untouched by the fix.
    let ex = line_with(rs, "let ex");
    assert!(ex.contains("0.0_f32"), "LocalV.x lost its f32 width in `{ex}`\n{rs}");
}

#[test]
fn imported_struct_field_in_method_arg_is_f64() {
    let rs = emitted_main(MATH, BOX_WITHIN);
    assert_all_f64(&rs);
}

/// `type Real = float` is a declaration the field's width is read through: with an f32 `x` elsewhere, only the
/// alias's target decides `Vec3.x`.
#[test]
fn float_alias_field_in_method_arg_is_f64() {
    let math = "pub type Real = float\npub struct Vec3 { pub x: Real, pub y: Real, pub z: Real }\n";
    let rs = emitted_main(math, BOX_WITHIN);
    assert_all_f64(&rs);
}

/// An alias of an alias resolves to the end of the chain.
#[test]
fn float_alias_chain_field_in_method_arg_is_f64() {
    let math = "pub type Scalar = float\npub type Real = Scalar\npub struct Vec3 { pub x: Real, pub y: Real, pub z: Real }\n";
    let rs = emitted_main(math, BOX_WITHIN);
    assert_all_f64(&rs);
}
