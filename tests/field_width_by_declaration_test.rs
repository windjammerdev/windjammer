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
//! declared, and through any chain of type aliases. A field read in a method-call argument must not take another
//! struct's width by sharing its name, and one method-call chain has one width for receiver, argument and literal.
//!
//! The field resolved by declaration is the narrow one: `math::Vec3 { x: f32 }` (imported by `main`). Every
//! homonym is `float` (f64): `LocalV { x: float }` declared in `main`, and `shapes::Sprite { x: float }` plus a
//! second `shapes::Vec3 { x: float }` in a module `main` never imports (so the bare name `Vec3` is ambiguous).
//! The fallbacks all land on f64, so `0.0_f32` on the line under test can only come from `math::Vec3`'s
//! declaration.

use std::fs;
use std::process::Command;
use tempfile::TempDir;

const MATH: &str = "pub struct Vec3 { pub x: f32, pub y: f32, pub z: f32 }\nimpl Vec3 {\n    pub fn new(x: f32, y: f32, z: f32) -> Vec3 { Vec3 { x: x, y: y, z: z } }\n}\n";

/// A module `main` does not import: `float` homonyms, including a second `Vec3`.
const SHAPES: &str = "pub struct Sprite { pub x: float, pub y: float }\npub struct Vec3 { pub x: float, pub y: float, pub z: float }\n";

/// A struct declared in `main` itself, with a `float` `x`.
const LOCAL_V: &str = "pub struct LocalV { pub x: float }\n";

/// The line under test: `a.x` is the imported `math::Vec3.x`. Nothing else on it or after it carries a width
/// (the return type is `bool`), so the literal is f32 only if `a.x` is resolved by declaration.
const REACH: &str = "fn reach(a: Vec3) -> bool {\n    let ax = a.x.max(0.0)\n    ax == ax\n}\n";

/// Control: `v.x` is `LocalV`'s own `float`; it stays f64.
const LOCAL_WITHIN: &str = "fn local_within(v: LocalV, r: float) -> bool {\n    let ex = v.x.max(0.0)\n    ex <= r\n}\n";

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

/// `let ax` reads only `math::Vec3.x` (f32 by declaration): the literal takes the receiver's width. Every
/// fallback (a homonym, the `bool` return, the f64 default) gives `0.0_f64`.
fn assert_reach_f32(rs: &str) {
    let line = line_with(rs, "let ax");
    assert!(line.contains("0.0_f32"), "literal not f32 in `{line}`\n{rs}");
    assert!(!line.contains("_f64"), "f64 literal in `{line}`\n{rs}");
    assert!(!line.contains("as f64"), "widening cast in `{line}`\n{rs}");
    // Control: the local struct's own `float` `x` is untouched by the fix.
    let ex = line_with(rs, "let ex");
    assert!(ex.contains("0.0_f64"), "LocalV.x lost its f64 width in `{ex}`\n{rs}");
}

#[test]
fn imported_struct_field_in_method_arg_is_f32() {
    let rs = emitted_main(MATH, REACH);
    assert_reach_f32(&rs);
}

/// `type Real32 = f32` is a declaration the field's width is read through: with `float` homonyms elsewhere,
/// only the alias's target decides `Vec3.x`. The alias is declared in `math`, not in `main`.
#[test]
fn float_alias_field_in_method_arg_is_f32() {
    let math = "pub type Real32 = f32\npub struct Vec3 { pub x: Real32, pub y: Real32, pub z: Real32 }\n";
    let rs = emitted_main(math, REACH);
    assert_reach_f32(&rs);
}

/// An alias of an alias resolves to the end of the chain.
#[test]
fn float_alias_chain_field_in_method_arg_is_f32() {
    let math = "pub type Scalar = f32\npub type Real32 = Scalar\npub struct Vec3 { pub x: Real32, pub y: Real32, pub z: Real32 }\n";
    let rs = emitted_main(math, REACH);
    assert_reach_f32(&rs);
}
