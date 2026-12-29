//! A closure that gives a value of another type than the place it stands in declares is refused with WJ0003 before the
//! program runs or is built (`src/check/closure_results.rs`; the types are the typed IR's, `src/typing/expr_types.rs`).
//! The check used to accept it: an interpreted run stopped when it reached the call, and a compiled build stopped in
//! rustc, without a place in the program. Only a result the declaration itself spells is judged.
//! Run: cargo test --release --test all -- closure_result_check_test::

use std::path::Path;
use std::process::{Command, Output};
use windjammer::diagnostics::Diagnostic;

const APPLY: &str = "fn apply(f: fn(int) -> int, n: int) -> int {\n    f(n)\n}\n\n";

fn check(src: &str) -> Vec<Diagnostic> {
    windjammer::check::check_sources(Path::new("."), &[("main.wj".to_string(), src.to_string())])
}

/// The text each finding points at, with its message.
fn wrong(src: &str) -> Vec<(String, String)> {
    let found = check(src);
    let others: Vec<_> = found
        .iter()
        .filter(|d| d.is_error() && !d.message.contains("what the closure returns"))
        .collect();
    assert!(others.is_empty(), "{others:?}\n{src}");
    found
        .iter()
        .filter(|d| d.message.contains("what the closure returns"))
        .map(|d| {
            assert_eq!(d.code, "WJ0003");
            let at = d.primary_span.as_ref().expect("a span");
            (
                src[at.byte_start..at.byte_end].to_string(),
                d.message.clone(),
            )
        })
        .collect()
}

fn one(src: &str, value: &str, declared: &str, found: &str) {
    let message = format!(
        "mismatched types: expected `{declared}`, found `{found}` in what the closure returns"
    );
    assert_eq!(wrong(src), [(value.to_string(), message)], "{src}");
}

fn wj(args: &[&str], dir: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_wj"))
        .args(args)
        .current_dir(dir)
        .output()
        .expect("wj runs")
}

/// The planted program: every way to run or build it stops on the same finding, and rustc never sees it.
#[test]
fn check_run_and_build_refuse_a_closure_with_the_wrong_result() {
    let dir = tempfile::tempdir().unwrap();
    let src =
        format!("{APPLY}fn main() {{\n    println(\"${{apply(|n| \"item ${{n}}\", 3)}}\")\n}}\n");
    std::fs::write(dir.path().join("main.wj"), src).unwrap();
    for args in [
        &["check", "main.wj"][..],
        &["run", "--interpret", "main.wj"],
        &["run", "--compiled", "main.wj"],
        &["build", "main.wj", "--output", "out"],
    ] {
        let out = wj(args, dir.path());
        let text = String::from_utf8_lossy(&out.stdout) + String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success(), "{args:?} accepts it:\n{text}");
        assert!(
            text.contains("WJ0003")
                && text.contains("expected `int`, found `string` in what the closure returns"),
            "{args:?}:\n{text}"
        );
        assert!(!text.contains("item 3"), "{args:?} runs it:\n{text}");
        assert!(!text.contains("E0308"), "{args:?} reaches rustc:\n{text}");
    }
}

#[test]
fn every_value_a_closure_gives_is_judged() {
    let main = |closure: &str| {
        format!(
            "{APPLY}fn main() {{\n    let r = apply({closure}, 3)\n    println(\"${{r}}\")\n}}\n"
        )
    };
    one(&main("|n| \"x\""), "\"x\"", "int", "string");
    one(&main("|n| n > 2"), "n > 2", "int", "bool");
    one(&main("|n| n as float"), "n as float", "int", "float");
    one(&main("|n| Some(n)"), "Some(n)", "int", "Option<int>");
    one(
        &main("|n| { let t = n + 1; \"x\" }"),
        "\"x\"",
        "int",
        "string",
    );
    // A `return` gives a value too, beside a last value that is right.
    one(
        &main("|n| { if n > 2 { return \"big\" } n }"),
        "\"big\"",
        "int",
        "string",
    );
}

/// Every place whose declaration spells the result: a parameter, a method, a field, a `let`, a function's own result, and
/// a method of a core type.
#[test]
fn every_declared_place_is_judged() {
    one(
        "struct Shop { rate: int }\nimpl Shop {\n    fn each(self, f: fn(int) -> string) -> string { f(self.rate) }\n}\nfn main() {\n    let s = Shop { rate: 2 }\n    println(\"${s.each(|n| n + 1)}\")\n}\n",
        "n + 1",
        "string",
        "int",
    );
    one(
        "struct Rule { test: fn(int) -> bool }\nfn main() {\n    let r = Rule { test: |n| n + 1 }\n    println(\"${(r.test)(2)}\")\n}\n",
        "n + 1",
        "bool",
        "int",
    );
    one(
        "fn main() {\n    let f: fn(int) -> string = |n| n * 2\n    println(\"${f(2)}\")\n}\n",
        "n * 2",
        "string",
        "int",
    );
    one(
        "fn doubled() -> fn(int) -> int {\n    |n| \"${n}\"\n}\nfn main() {\n    println(\"${doubled()(2)}\")\n}\n",
        "\"${n}\"",
        "int",
        "string",
    );
    one(
        "fn main() {\n    let xs = [1, 2, 3]\n    let kept: Vec<int> = xs.filter(|x| x + 1).collect()\n    println(\"${kept.len()}\")\n}\n",
        "x + 1",
        "bool",
        "int",
    );
}

/// What is not certain is not judged: a result an argument chose, a type parameter, another integer width, an untyped
/// number, a value that is not used, a value that never comes, and anything that can be walked.
#[test]
fn a_result_no_declaration_spells_is_not_judged() {
    for src in [
        // `U` is whatever the closure gives.
        "fn twice<U>(f: fn(int) -> U) -> U { f(2) }\nfn main() { println(\"${twice(|n| \"x\")}\") }\n",
        "fn main() {\n    let total = [1.5, 2.0].fold(0.0, |a, x| a + x)\n    println(\"${total}\")\n}\n",
        &format!("{APPLY}fn main() {{ println(\"${{apply(|n| n * 2, 3)}}\") }}\n"),
        "fn scale(f: fn(float) -> float) -> float { f(2.0) }\nfn main() { println(\"${scale(|x| 1)}\") }\n",
        "fn size(f: fn(string) -> usize) -> usize { f(\"abc\") }\nfn main() { println(\"${size(|s| s.len())}\") }\n",
        &format!("{APPLY}fn main() {{ println(\"${{apply(|n| {{ if n > 9 {{ panic(\"big\") }} n }}, 3)}}\") }}\n"),
        "fn main() {\n    let words = [\"1\", \"x\"]\n    let all: Vec<int> = words.flat_map(|w| w.parse::<int>().ok()).collect()\n    println(\"${all.len()}\")\n}\n",
    ] {
        assert_eq!(wrong(src), [], "{src}");
    }
}

/// The file imports a name, or everything, from another module and also has an inner module that declares the name: the
/// call means the other one.
#[test]
fn a_name_from_another_file_is_not_the_inner_one() {
    let other = "pub fn apply(f: fn(int) -> string) -> string {\n    f(1)\n}\n";
    for import in ["use other::apply", "use other::{apply}", "use other::*"] {
        let main = format!("{import}\n\nmod sizes {{\n    pub fn apply(f: fn(int) -> int) -> int {{ f(1) }}\n}}\nfn main() {{\n    println(\"${{apply(|n| \"a\")}} ${{sizes::apply(|n| n + 1)}}\")\n}}\n");
        let files = [("main.wj", main.as_str()), ("other.wj", other)];
        let files = files.map(|(f, t)| (f.to_string(), t.to_string()));
        let found = windjammer::check::check_sources(Path::new("."), &files);
        let errors: Vec<_> = found.iter().filter(|d| d.is_error()).collect();
        assert!(errors.is_empty(), "{import}: {errors:?}");
    }
}

/// Two modules can declare one name differently: which one a call means is not known to this check, so it says nothing.
#[test]
fn a_name_two_modules_declare_is_not_judged() {
    let src = "mod shapes {\n    pub fn apply(f: fn(int) -> string) -> string { f(1) }\n}\nmod sizes {\n    pub fn apply(f: fn(int) -> int) -> int { f(1) }\n}\nfn main() {\n    println(\"${shapes::apply(|n| \"a\")} ${sizes::apply(|n| n + 1)}\")\n}\n";
    assert_eq!(wrong(src), []);
}
