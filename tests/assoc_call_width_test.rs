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

//! A numeric method called through its type (`u8::count_zeros(5)`) runs at that type's width in the interpreter, for
//! every method `std/rust_core.wji` declares with a receiver. The interpreter used to do so for a list of thirty names;
//! the literal receiver of any other method kept the default width, so `u8::count_zeros(5)` was 62.

use std::process::Command;
use windjammer::stdlib_surface::int_receivers::missing_on_int;
use windjammer::typing::core_surface::{is_receiver_type, CoreSurface};

fn run(mode: &str, src: &str) -> String {
    let dir = tempfile::TempDir::new().unwrap();
    let file = dir.path().join("main.wj");
    std::fs::write(&file, src).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_wj"))
        .args(["run", mode])
        .arg(&file)
        .current_dir(dir.path())
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{mode}: {}\n{src}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

/// For every method of `trait surface_trait`: the call through the type and the call on a local of that type.
fn both_spellings(
    surface: &CoreSurface,
    surface_trait: &str,
    ty: &str,
    receiver: &str,
    operand: &str,
) -> Vec<(String, String)> {
    let declared = surface
        .entries()
        .into_iter()
        .filter(|(t, _)| t == surface_trait);
    declared
        .filter(|(_, m)| missing_on_int(ty, m).is_none())
        .filter_map(|(_, m)| {
            let (_, _, params, _) = surface.declared(surface_trait, &m)?; // `None` for a function without a receiver
            let args: Vec<&str> = params
                .iter()
                .map(|p| if is_receiver_type(p) { operand } else { "2" })
                .collect();
            let through_type: Vec<&str> = std::iter::once(receiver)
                .chain(args.iter().copied())
                .collect();
            Some((
                format!("{ty}::{m}({})", through_type.join(", ")),
                format!("{ty}_value.{m}({})", args.join(", ")),
            ))
        })
        .collect()
}

#[test]
fn every_declared_method_called_through_its_type_has_that_width() {
    let surface = CoreSurface::parse();
    let mut calls = Vec::new();
    let mut locals = String::new();
    for ty in [
        "i8", "i16", "i32", "i64", "u8", "u16", "u32", "u64", "usize",
    ] {
        locals.push_str(&format!("    let {ty}_value: {ty} = 5\n"));
        calls.extend(both_spellings(&surface, "Integer", ty, "5", "3"));
    }
    for ty in ["f32", "f64"] {
        locals.push_str(&format!("    let {ty}_value: {ty} = 0.7\n"));
        calls.extend(both_spellings(&surface, "Float", ty, "0.7", "0.9"));
    }
    assert!(
        calls.len() > 400,
        "the surface declares the numeric methods: {}",
        calls.len()
    );
    let line = |(a, b): &(String, String)| format!("    println(\"${{{a}:?}} ${{{b}:?}}\")\n");
    let body: String = calls.iter().map(line).collect();
    let out = run("--interpret", &format!("fn main() {{\n{locals}{body}}}\n"));
    assert_eq!(out.lines().count(), calls.len());
    let differ: Vec<String> = calls
        .iter()
        .zip(out.lines())
        .filter(|(_, line)| line.split_once(' ').is_none_or(|(a, b)| a != b))
        .map(|((a, b), line)| format!("{a} and {b}: {line}"))
        .collect();
    assert!(
        differ.is_empty(),
        "{} of {} calls differ:\n{}",
        differ.len(),
        calls.len(),
        differ.join("\n")
    );
}

/// The values are rustc's: the compiled program prints them too.
#[test]
fn both_engines_print_the_same_for_a_call_through_the_type() {
    let cases = [
        ("u8::count_zeros(5)", "6"),
        ("i32::swap_bytes(1)", "16777216"),
        ("u8::rotate_left(129, 1)", "3"),
        ("u16::reverse_bits(1)", "32768"),
        ("u8::wrapping_neg(1)", "255"),
        ("i8::checked_neg(-128).is_none()", "true"),
        ("u8::saturating_mul(100, 3)", "255"),
        ("f32::tan(1.0)", "1.5574077"),
        ("f32::log10(2.0)", "0.30103"),
        ("u8::leading_zeros(5)", "5"),
        ("f32::sin(1.0)", "0.84147096"),
        ("f32::ln(0.7)", "-0.35667497"),
    ];
    let body: String = cases
        .iter()
        .map(|(call, _)| format!("    println(\"${{{call}}}\")\n"))
        .collect();
    let src = format!("fn main() {{\n{body}}}\n");
    let want: String = cases
        .iter()
        .map(|(_, value)| format!("{value}\n"))
        .collect();
    assert_eq!(run("--compiled", &src), want, "compiled");
    assert_eq!(run("--interpret", &src), want, "interpreted");
}
