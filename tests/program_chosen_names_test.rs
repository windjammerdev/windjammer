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

//! A name some program chose for a type, a field or a module means nothing to the compiler: the declaration decides.
//! Each program below is compiled and run under two sets of names and prints the same as when interpreted.

#[path = "common/scratch.rs"]
mod scratch;
#[path = "common/test_utils.rs"]
mod test_utils;
use scratch::Scratch;
use std::process::Command;

const WJ: &str = env!("CARGO_BIN_EXE_wj");

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).replace("\r\n", "\n")
}

/// Writes `files` (the first is the entry `main.wj`), builds them and gives the folder and the generated `main.rs`.
fn build(files: &[(&str, &str)]) -> (Scratch, String) {
    let dir = Scratch::new("chosen-names");
    for (file, src) in files {
        std::fs::write(dir.join(file), src).unwrap();
    }
    let build = Command::new(WJ)
        .args(["build", "--no-cargo", "--no-lint", "-o", "out", files[0].0])
        .current_dir(dir.path())
        .output()
        .unwrap();
    assert!(
        build.status.success(),
        "wj build: {}{}",
        text(&build.stdout),
        text(&build.stderr)
    );
    let rust = std::fs::read_to_string(dir.join("out").join("main.rs")).unwrap();
    (dir, rust)
}

/// The program prints `expected` both compiled and interpreted. Gives the generated `main.rs`.
fn agree(files: &[(&str, &str)], expected: &str) -> String {
    let (dir, rust) = build(files);
    let bin = dir.join(format!("main_bin{}", std::env::consts::EXE_SUFFIX));
    let rustc = Command::new("rustc")
        .args(["--edition", "2021", "-A", "warnings", "-o"])
        .arg(&bin)
        .arg(dir.join("out").join("main.rs"))
        .output()
        .unwrap();
    assert!(
        rustc.status.success(),
        "rustc: {}\n{rust}",
        text(&rustc.stderr)
    );
    let compiled = Command::new(&bin).output().unwrap();
    assert_eq!(
        text(&compiled.stdout),
        expected,
        "compiled: {}\n{rust}",
        text(&compiled.stderr)
    );
    let interpreted = Command::new(WJ)
        .args(["run", "--interpret", "--no-lint", files[0].0])
        .current_dir(dir.path())
        .output()
        .unwrap();
    assert_eq!(
        text(&interpreted.stdout),
        expected,
        "interpreted: {}",
        text(&interpreted.stderr)
    );
    rust
}

const KEPT: &str = "pub struct Kept<T> { inner: T }\nimpl<T> Kept<T> {\n    pub fn new(x: T) -> Kept<T> { Kept { inner: x } }\n}\n";

/// A struct that holds an `int` one level down. The number in `Kept::new(3)` is that `int`, whatever the struct is called.
#[test]
fn a_number_kept_in_a_struct_is_its_int_whatever_the_struct_is_called() {
    for name in ["Meter", "Counter", "Reading"] {
        let src = format!(
            "{KEPT}pub struct {name} {{ level: Kept<int>, label: string }}\n\
             pub fn started() -> {name} {{\n    let level = Kept::new(3)\n    {name} {{ level: level, label: \"up\" }}\n}}\n\
             fn main() {{\n    let m = started()\n    println(\"${{m.level.inner}} ${{m.label}}\")\n}}\n"
        );
        agree(&[("main.wj", &src)], "3 up\n");
    }
}

/// The same through a `type` alias, on its own, in a tuple, in an `Option` and through a second alias.
#[test]
fn a_type_alias_stands_for_its_target_whatever_it_is_called() {
    for name in ["Tally", "SharedInt"] {
        for (ret, value, shown) in [
            ("NAME", "kept", "started().inner.inner"),
            ("(bool, NAME)", "(true, kept)", "started().1.inner.inner"),
            ("Again", "kept", "started().inner.inner"),
        ] {
            let src = format!(
                "{KEPT}pub type NAME = Kept<Kept<int>>\npub type Again = NAME\n\
                 pub fn started() -> {ret} {{\n    let one = Kept::new(4)\n    let kept = Kept::new(one)\n    {value}\n}}\n\
                 fn main() {{\n    println(\"${{{shown}}}\")\n}}\n"
            )
            .replace("NAME", name);
            agree(&[("main.wj", &src)], "4\n");
        }
    }
}

/// `-> Self` in `impl Grid` says what `-> Grid` says, on its own, in a tuple and in an `Option`: the same Rust, but for the
/// word itself. `i32` fields keep their width too.
#[test]
fn a_result_written_self_is_the_type_of_its_impl() {
    for (field, literal) in [("int", "3_000_000_000"), ("i32", "3")] {
        for (ret, value, shown) in [
            ("GRID", "g", "made.level.inner"),
            ("(GRID, bool)", "(g, true)", "made.0.level.inner"),
            (
                "Option<GRID>",
                "Some(g)",
                "made.map(|g| g.level.inner).unwrap_or(0)",
            ),
        ] {
            let rust = ["Self", "Grid"].map(|word| {
                let src = format!(
                    "{KEPT}pub struct Grid {{ level: Kept<{field}>, k: int }}\nimpl Grid {{\n    pub fn made() -> {} {{\n        \
                     let n = {literal}\n        let level = Kept::new(n)\n        let g = Grid {{ level: level, k: 1 }}\n        \
                     {value}\n    }}\n}}\nfn main() {{\n    let made = Grid::made()\n    println(\"${{{shown}}}\")\n}}\n",
                    ret.replace("GRID", word)
                );
                let expected = format!("{}\n", literal.replace('_', ""));
                agree(&[("main.wj", &src)], &expected)
            });
            assert_eq!(
                rust[0].replace("Self", "Grid"),
                rust[1].replace("Self", "Grid"),
                "`{ret}` with `{field}`"
            );
        }
    }
}

/// `let n = 3` whose value ends up in the `int` one level down in the result: it is that `int` from the start.
#[test]
fn a_literal_let_takes_the_width_the_result_holds() {
    for (field, literal) in [("int", "3_000_000_000"), ("i32", "3")] {
        let src = format!(
            "{KEPT}pub struct Meter {{ level: Kept<{field}> }}\n\
             pub fn started() -> Meter {{\n    let mut n = {literal}\n    n += 1\n    let level = Kept::new(n)\n    Meter {{ level: level }}\n}}\n\
             fn main() {{ println(\"${{started().level.inner}}\") }}\n"
        );
        let expected = if field == "int" {
            "3000000001\n"
        } else {
            "4\n"
        };
        agree(&[("main.wj", &src)], expected);
    }
}

/// The payload of an enum's variant is a declaration like a field.
#[test]
fn an_enum_that_carries_an_int_keeps_its_numbers() {
    let src = format!(
        "{KEPT}pub enum Reading {{ Level(Kept<int>), Missing }}\n\
         pub fn started() -> Reading {{\n    let level = Kept::new(5)\n    Reading::Level(level)\n}}\n\
         fn main() {{\n    match started() {{\n        Reading::Level(k) => println(\"${{k.inner}}\"),\n        Reading::Missing => println(\"none\"),\n    }}\n}}\n"
    );
    agree(&[("main.wj", &src)], "5\n");
}

/// The declaration decides: with `i32` in the place of `int`, the same number is an `i32`.
#[test]
fn a_changed_declaration_changes_the_number() {
    let program = |held: &str, name: &str| {
        format!(
            "{KEPT}pub struct {name} {{ level: Kept<{held}> }}\n\
             pub fn started() -> {name} {{\n    let level = Kept::new(3)\n    {name} {{ level: level }}\n}}\n\
             fn main() {{\n    println(\"${{started().level.inner}}\")\n}}\n"
        )
    };
    for name in ["Meter", "Counter"] {
        let narrow = agree(&[("main.wj", &program("i32", name))], "3\n");
        assert!(narrow.contains("Kept::new(3_i32)"), "{name}:\n{narrow}");
        let wide = agree(&[("main.wj", &program("int", name))], "3\n");
        assert!(!wide.contains("3_i32"), "{name}:\n{wide}");
    }
}

/// An alias another module declares is not in sight of this file: its numbers are left to rustc, not cut to an `i32`.
#[test]
fn an_alias_of_another_module_is_not_guessed_about() {
    for name in ["Tally", "SharedInt"] {
        let main = format!(
            "mod shared\nuse crate::shared::Kept\nuse crate::shared::{name}\n\
             pub fn started() -> {name} {{\n    let kept = Kept::new(6)\n    kept\n}}\n\
             fn main() {{\n    println(\"${{started().inner}}\")\n}}\n"
        );
        let shared = format!("{KEPT}pub type {name} = Kept<int>\n");
        agree(&[("main.wj", &main), ("shared.wj", &shared)], "6\n");
    }
}

/// `std/sync/atomic.wj` declares what an `AtomicI64` holds; a program's own type of that name holds what it declares.
#[test]
fn a_std_type_holds_the_int_its_std_file_declares() {
    let of_std = format!(
        "use std::sync::atomic::AtomicI64\n{KEPT}\
         pub fn started() -> AtomicI64 {{\n    let first = Kept::new(7)\n    AtomicI64::new(first.inner)\n}}\n"
    );
    test_utils::assert_stdlib_runtime_links(&of_std, &["AtomicI64::new"]);
    let own = format!(
        "{KEPT}pub struct AtomicI64 {{ level: Kept<i32> }}\n\
         pub fn started() -> AtomicI64 {{\n    let first = Kept::new(7)\n    AtomicI64 {{ level: first }}\n}}\n\
         fn main() {{\n    println(\"${{started().level.inner}}\")\n}}\n"
    );
    let rust = agree(&[("main.wj", &own)], "7\n");
    assert!(rust.contains("Kept::new(7_i32)"), "{rust}");
}

/// `WJ_DEBUG_GLOB_IMPORT=1` traces the re-exports of every module, not of the ones with a certain name.
#[test]
fn the_import_trace_shows_every_module() {
    let trace = |module: &str, ty: &str| {
        let dir = Scratch::new("import-trace");
        let src = dir.join("src").join(module);
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(
            dir.join("src").join("lib.wj"),
            format!("pub mod {module}\n"),
        )
        .unwrap();
        for (file, text) in [
            (
                "mod.wj",
                format!("pub mod tree\npub mod walk\npub use tree::{ty}\n"),
            ),
            (
                "tree.wj",
                format!("pub struct {ty} {{ pub height: int }}\n"),
            ),
            (
                "walk.wj",
                format!("use super::*\npub fn tall(t: {ty}) -> bool {{ t.height > 3 }}\n"),
            ),
        ] {
            std::fs::write(src.join(file), text).unwrap();
        }
        let out = Command::new(WJ)
            .args([
                "build",
                "src",
                "-o",
                "out",
                "--library",
                "--module-file",
                "--no-cargo",
            ])
            .env("WJ_DEBUG_GLOB_IMPORT", "1")
            .current_dir(dir.path())
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", text(&out.stderr));
        let lines: Vec<String> = text(&out.stderr)
            .replace(module, "MODULE")
            .replace(ty, "TYPE")
            .lines()
            .filter(|l| l.contains("MODULE"))
            .filter(|l| !l.contains("file="))
            .map(str::to_string)
            .collect();
        (lines, text(&out.stderr))
    };
    let (garden, raw) = trace("garden", "Plant");
    for wanted in [
        "  module \"garden\": 1 exports",
        "    Plant → garden::tree::Plant",
    ] {
        assert!(
            raw.lines().any(|l| l == wanted),
            "no line {wanted:?}:\n{raw}"
        );
    }
    assert!(
        raw.lines()
            .any(|l| l.starts_with("=== WJ_DEBUG: file=") && l.ends_with(r#"["garden", "tree"]"#)),
        "{raw}"
    );
    // the same package under other names gives the same trace
    assert_eq!(garden, trace("dialogue", "DialogueTree").0);
}
