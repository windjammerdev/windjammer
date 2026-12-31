//! W0022 (SPEC-INTR-009): a declaration of the program that replaces an always-available name is reported once, at the
//! declaration, in every engine. `always_available_names_test.rs` has what such a program does.
#![cfg(any(
    not(any(
        feature = "parser_tests",
        feature = "analyzer_tests",
        feature = "codegen_tests",
        feature = "interpreter_tests",
        feature = "conformance_tests",
        feature = "integration_tests",
    )),
    feature = "conformance_tests",
))]

#[path = "common/scratch.rs"]
mod scratch;
use scratch::Scratch;
use std::process::{Command, Stdio};
use windjammer::resolve::{always_available, Ns};

/// The names W0022 reports for the program `files` (`main.wj` first), sorted, with the output for a failure message.
fn reported(args: &[&str], files: &[(&str, &str)]) -> (Vec<String>, String) {
    let dir = Scratch::new("always_available_warning");
    for (file, text) in files {
        std::fs::write(dir.path().join(file), text).unwrap();
    }
    let out = Command::new(env!("CARGO_BIN_EXE_wj"))
        .args(args)
        .current_dir(dir.path())
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let shown = format!(
        "{args:?}\n{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.status.success(), "{shown}");
    let mut names: Vec<String> = shown
        .lines()
        .filter_map(|l| l.strip_prefix("warning[W0022]: this `"))
        .filter_map(|l| l.split('`').next())
        .map(str::to_string)
        .collect();
    names.sort();
    (names, shown)
}

/// Every engine accepts the program and reports exactly `expected`, each once.
#[track_caller]
fn assert_reported(files: &[(&str, &str)], expected: &[&str]) {
    let mut expected = expected.to_vec();
    expected.sort_unstable();
    for args in [
        &["check", "main.wj"][..],
        &["build", "--no-cargo", "-o", "out", "main.wj"],
        &["run", "--interpret", "main.wj"],
        &["run", "--compiled", "main.wj"],
    ] {
        let (names, shown) = reported(args, files);
        assert_eq!(names, expected, "{shown}");
    }
}

/// A program that declares every name of the list: the functions, `None` as a constant, and the types.
fn declares_every_name() -> (String, Vec<&'static str>) {
    let (values, types) = (always_available(Ns::Value), always_available(Ns::Type));
    let value = |n: &&str| match *n {
        "None" => "pub const None: int = 3\n".to_string(),
        n => format!("pub fn {n}(a: int) -> int {{ a }}\n"),
    };
    let text = values
        .iter()
        .map(value)
        .chain(
            types
                .iter()
                .map(|n| format!("pub struct {n} {{ pub size: int }}\n")),
        )
        .collect();
    (text, [values, types].concat())
}

#[test]
fn every_name_of_the_list_is_reported_once_at_its_declaration() {
    let (declared, names) = declares_every_name();
    let main = format!("{declared}fn main() {{\n}}\n");
    assert_reported(&[("main.wj", &main)], &names);
    // declared in one file, imported and called in another
    let main = "mod own\nuse crate::own::*\nfn main() {\n    let _n = println(1) + debug(2)\n}\n";
    assert_reported(&[("main.wj", main), ("own.wj", &declared)], &names);
}

#[test]
fn a_method_a_variant_a_module_and_a_new_name_for_an_import_are_not_reported() {
    let main = "mod own\nuse crate::own::mine as println\nstruct P { n: int }\nimpl P {\n    fn debug(self) -> int { self.n }\n}\n\
                enum Shape { Box(int), None, print(int) }\nmod Vec {\n    pub fn two() -> int { 2 }\n}\n\
                fn through(assert: fn(int) -> int) -> int { assert(1) }\nfn main() {\n    let p = P { n: 1 }\n    \
                let drop = |a: int| a + 1\n    let _s = Shape::Box(3)\n    \
                let _n = p.debug() + Vec::two() + println(1) + drop(1) + through(drop)\n}\n";
    let own = "pub fn mine(a: int) -> int { a }\n";
    assert_reported(&[("main.wj", main), ("own.wj", own)], &[]);
}

/// `--no-lint` hides the warning, as it hides the lints.
#[test]
fn no_lint_hides_the_warning_in_an_interpreted_run_and_in_a_build() {
    let main = "fn assert(a: int) -> int { a }\nfn main() {\n    println(\"${assert(2)}\")\n}\n";
    for args in [
        &["run", "--interpret", "--no-lint", "main.wj"][..],
        &["build", "--no-lint", "--no-cargo", "main.wj", "-o", "out"],
    ] {
        let (names, shown) = reported(args, &[("main.wj", main)]);
        assert!(names.is_empty(), "{shown}");
    }
}
