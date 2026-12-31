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

//! End-to-end pins for the bare-pass hints of plain calls (C3 lexical scope): a plain call `f(x)` with a bare
//! binding records a shared-borrow hint only on the function its own module declares or imports. Never on a
//! same-named private function of a sibling module, never on a free function when the name is a local closure,
//! and never on a trait's static function. Each layout runs on the interpreter and as a compiled program, and
//! builds as a library.
//!
//! The passthrough pass follows the same scope: a call through a closure bound by a `let`, inside an `if` block,
//! or by a match arm forwards to the closure, not to a sibling's same-named free function. And a key's body is its
//! own module's: a sibling's homonym body is never chosen by module order.

use std::fs;
use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

const WJ: &str = env!("CARGO_BIN_EXE_wj");

fn write_files(dir: &Path, files: &[(&str, &str)]) {
    fs::create_dir_all(dir).unwrap();
    for (name, body) in files {
        fs::write(dir.join(name), body).unwrap();
    }
}

fn generated_sources(out: &Path) -> String {
    let mut names: Vec<_> = fs::read_dir(out)
        .map(|d| d.filter_map(|e| e.ok()).map(|e| e.path()).collect())
        .unwrap_or_default();
    names.sort();
    names
        .iter()
        .filter(|p| p.extension().is_some_and(|x| x == "rs"))
        .map(|p| {
            format!(
                "--- {} ---\n{}",
                p.display(),
                fs::read_to_string(p).unwrap_or_default()
            )
        })
        .collect()
}

fn wj_build(args: &[&str], src: &Path, out: &Path) {
    let b = Command::new(WJ)
        .arg("build")
        .args(args)
        .args(["--no-cargo", "--no-lint", "-o"])
        .arg(out)
        .arg(src)
        .output()
        .expect("wj build");
    assert!(
        b.status.success(),
        "wj build failed:\n{}",
        String::from_utf8_lossy(&b.stderr)
    );
}

fn rustc(out: &Path, root: &str, crate_type: &str, bin: &Path) {
    let c = Command::new("rustc")
        .arg(out.join(root))
        .args([
            "--edition",
            "2021",
            "-A",
            "warnings",
            "--crate-type",
            crate_type,
            "-o",
        ])
        .arg(bin)
        .output()
        .expect("rustc");
    assert!(
        c.status.success(),
        "generated Rust does not compile:\n{}\n{}",
        String::from_utf8_lossy(&c.stderr),
        generated_sources(out)
    );
}

/// `modules` run from `main` on both engines, and build as a library on their own. Returns the library's Rust.
fn assert_layout(main: &str, modules: &[(&str, &str)], want: &str) -> String {
    let tmp = TempDir::new().unwrap();
    let src = tmp.path().join("src");
    let mut files = modules.to_vec();
    files.push(("main.wj", main));
    write_files(&src, &files);

    let o = Command::new(WJ)
        .args(["run", "--interpret", "--no-lint"])
        .arg(src.join("main.wj"))
        .output()
        .expect("wj run --interpret");
    assert!(
        o.status.success(),
        "interpreter failed:\n{}",
        String::from_utf8_lossy(&o.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&o.stdout),
        want,
        "interpreter output"
    );

    let out = tmp.path().join("out");
    wj_build(&[], &src, &out);
    let bin = tmp.path().join("prog");
    rustc(&out, "main.rs", "bin", &bin);
    let r = Command::new(&bin).output().unwrap();
    assert!(r.status.success());
    assert_eq!(String::from_utf8_lossy(&r.stdout), want, "compiled output");

    let lib = tmp.path().join("lib");
    write_files(&lib, modules);
    let lib_out = tmp.path().join("lib_out");
    wj_build(&["--library", "--module-file"], &lib, &lib_out);
    rustc(
        &lib_out,
        "mod.rs",
        "lib",
        &tmp.path().join("liblayout.rlib"),
    );
    generated_sources(&lib_out)
}

/// Two sibling modules each declare a private `note`; one passes a bare binding, the other's `note` keeps its
/// owned `msg` (it stores it).
#[test]
fn sibling_private_homonym_keeps_its_own_modes() {
    const PA: &str = r#"fn note(code: u32, msg: string) -> usize {
    let mut kept: Vec<string> = Vec::new()
    kept.push(msg)
    kept.len() + (code as usize)
}

pub fn run_a() -> usize {
    note(3, "negative")
}
"#;
    const PB: &str = r#"fn note(code: u32, text: string) -> usize {
    text.len() + (code as usize)
}

pub fn run_b(text: string) -> usize {
    let c = 4
    note(c, text)
}
"#;
    let main =
        "mod pa\nmod pb\nfn main() {\n    println(\"${pa::run_a()} ${pb::run_b(\"abc\")}\")\n}\n";
    assert_layout(main, &[("pa.wj", PA), ("pb.wj", PB)], "4 7\n");
}

/// A closure named like a sibling module's private free function is what the plain call calls.
#[test]
fn local_closure_named_like_a_free_fn_is_the_callee() {
    const FA: &str = r#"pub struct Fault {
    pub code: u32,
    pub msg: string,
}

pub fn make_fault(code: u32, msg: string) -> Fault {
    Fault { code: code, msg: msg }
}

fn fail(code: u32, msg: string) -> Fault {
    make_fault(code, msg)
}

pub fn report() -> Fault {
    fail(3, "negative")
}
"#;
    const FB: &str = r#"pub fn count(text: string) -> usize {
    let fail = |c: u32, t: string| t.len() + (c as usize)
    let c = 1
    fail(c, text)
}
"#;
    let main = "mod fa\nmod fb\nfn main() {\n    let f = fa::report()\n    println(\"${f.code} ${f.msg} ${fb::count(\"abc\")}\")\n}\n";
    assert_layout(main, &[("fa.wj", FA), ("fb.wj", FB)], "3 negative 4\n");
}

/// A trait's static `make` shares its name with another module's free `make`.
#[test]
fn trait_static_fn_homonym_keeps_its_own_modes() {
    const TA: &str = r#"trait Maker {
    fn make(label: string, n: usize) -> Self
}

pub struct Widget {
    pub label: string,
}

impl Maker for Widget {
    fn make(label: string, n: usize) -> Widget {
        Widget { label: label }
    }
}

pub fn build() -> Widget {
    Widget::make("w", 1)
}
"#;
    const TB: &str = r#"fn make(label: string, n: usize) -> usize {
    label.len() + n
}

pub fn measure(text: string) -> usize {
    let k = 2
    make(text, k)
}
"#;
    let main = "mod ta\nmod tb\nfn main() {\n    let w = ta::build()\n    println(\"${w.label} ${tb::measure(\"abc\")}\")\n}\n";
    assert_layout(main, &[("ta.wj", TA), ("tb.wj", TB)], "w 5\n");
}

/// `pa`'s private `note` reads its text; `pb`'s `run_b` forwards its own through a local closure named `note`
/// that stores it (`pb` binds and calls it). `run_b` keeps an owned `text` in the program and in the library.
fn assert_local_closure_forward(pb: &str) {
    const PA: &str = r#"fn note(code: u32, text: string) -> usize {
    text.len() + (code as usize)
}

pub fn run_a() -> usize {
    note(3, "negative")
}
"#;
    let main = "mod pa\nmod pb\nfn main() {\n    println(\"${pa::run_a()} ${pb::demo()}\")\n}\n";
    let lib = assert_layout(main, &[("pa.wj", PA), ("pb.wj", pb)], "11 5\n");
    assert!(
        lib.contains("pub fn run_b(text: String)"),
        "run_b forwards text to a closure that stores it:\n{lib}"
    );
}

const DEMO: &str = r#"
pub fn demo() -> usize {
    run_b("abc")
}
"#;

/// A `let`-bound closure named like a sibling's free function.
#[test]
fn passthrough_follows_let_bound_closure() {
    let pb = format!(
        "{}{DEMO}",
        r#"pub fn run_b(text: string) -> usize {
    let note = |c: u32, t: string| {
        let mut kept: Vec<string> = Vec::new()
        kept.push(t)
        kept.len() + (c as usize)
    }
    let c = 4
    note(c, text)
}
"#
    );
    assert_local_closure_forward(&pb);
}

/// The same closure bound inside an `if` block.
#[test]
fn passthrough_follows_closure_bound_in_if_block() {
    let pb = format!(
        "{}{DEMO}",
        r#"pub fn run_b(text: string) -> usize {
    let c = 4
    let keep = true
    if keep {
        let note = |c: u32, t: string| {
            let mut kept: Vec<string> = Vec::new()
            kept.push(t)
            kept.len() + (c as usize)
        }
        return note(c, text)
    }
    0
}
"#
    );
    assert_local_closure_forward(&pb);
}

/// The same closure bound by a match arm.
#[test]
fn passthrough_follows_closure_bound_by_match_arm() {
    let pb = format!(
        "{}{DEMO}",
        r#"pub fn run_b(text: string) -> usize {
    let keep = |c: u32, t: string| {
        let mut kept: Vec<string> = Vec::new()
        kept.push(t)
        kept.len() + (c as usize)
    }
    let c = 4
    match Some(keep) {
        Some(note) => note(c, text),
        None => 0,
    }
}
"#
    );
    assert_local_closure_forward(&pb);
}

/// `pb`'s private `note` stores its text and `run_b` forwards its own to it; a sibling `sibling` declares a `note`
/// that only reads. `run_b` keeps an owned `text` whichever module comes first.
fn assert_homonym_body_is_own_module(sibling: &str) {
    const READER: &str = r#"fn note(code: u32, text: string) -> usize {
    text.len() + (code as usize)
}

pub fn run_a() -> usize {
    note(3, "negative")
}
"#;
    const PB: &str = r#"fn note(code: u32, msg: string) -> usize {
    let mut kept: Vec<string> = Vec::new()
    kept.push(msg)
    kept.len() + (code as usize)
}

pub fn run_b(text: string) -> usize {
    let c = 4
    note(c, text)
}
"#;
    let main = format!(
        "mod {sibling}\nmod pb\nfn main() {{\n    println(\"${{{sibling}::run_a()}} ${{pb::run_b(\"abc\")}}\")\n}}\n"
    );
    let file = format!("{sibling}.wj");
    let lib = assert_layout(&main, &[(file.as_str(), READER), ("pb.wj", PB)], "11 5\n");
    assert!(
        lib.contains("pub fn run_b(text: String)"),
        "run_b forwards text to its own module's storing note:\n{lib}"
    );
}

/// The reading homonym's module sorts before `pb`.
#[test]
fn homonym_body_is_own_module_when_sibling_sorts_first() {
    assert_homonym_body_is_own_module("pa");
}

/// The reading homonym's module sorts after `pb`.
#[test]
fn homonym_body_is_own_module_when_sibling_sorts_last() {
    assert_homonym_body_is_own_module("pz");
}
