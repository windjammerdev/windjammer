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
    feature = "interpreter_tests",
))]

//! ADR-0051: a trait method that writes no `self` is an associated function, as in Rust. It is emitted without a
//! receiver in the trait and in every implementation, `Type::name(..)`, `Self::name(..)` and `T::name(..)` call it,
//! and both engines agree. A trait method that writes `self` is an instance method.
//!
//! Mutants (each must turn the named tests red):
//! - the trait emitter (`item_generation.rs`) pushes a receiver again for a no-self trait method that does not return
//!   `Self`: the five parity tests fail to compile (E0061 / E0185);
//! - `analyze_trait_method` seeds `self` again for a no-self method: the same tests;
//! - `extend_implicit_self_parameters` stops following the trait's declaration: the default-body and `Self::` tests;
//! - `assoc_receiver::run` is not called from `check/local_mut/mod.rs`: `an_implementation_that_needs_self_...`;
//! - `Interpreter::receiverless_trait_call` always answers `None`: `the_interpreter_refuses_...`.

use std::fs;
use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

const WJ: &str = env!("CARGO_BIN_EXE_wj");

fn write_main(dir: &Path, src: &str) {
    fs::create_dir_all(dir).unwrap();
    fs::write(dir.join("main.wj"), src).unwrap();
}

fn interpreted(dir: &Path) -> String {
    let o = Command::new(WJ)
        .args(["run", "--interpret", "--no-lint"])
        .arg(dir.join("main.wj"))
        .output()
        .expect("wj run --interpret");
    assert!(o.status.success(), "interpreter failed:\n{}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).to_string()
}

fn emitted(dir: &Path) -> String {
    let tmp = TempDir::new().unwrap();
    let out = tmp.path().join("out");
    let b = Command::new(WJ)
        .arg("build")
        .arg(dir)
        .arg("-o")
        .arg(&out)
        .args(["--no-cargo", "--no-lint"])
        .output()
        .expect("wj build");
    assert!(b.status.success(), "wj build failed:\n{}", String::from_utf8_lossy(&b.stderr));
    fs::read_to_string(out.join("main.rs")).expect("main.rs")
}

fn compiled(dir: &Path) -> String {
    let tmp = TempDir::new().unwrap();
    let src = tmp.path().join("root.rs");
    fs::write(&src, emitted(dir)).unwrap();
    let bin = tmp.path().join("prog");
    let c = Command::new("rustc")
        .arg(&src)
        .arg("-o")
        .arg(&bin)
        .args(["--edition", "2021", "-A", "warnings"])
        .output()
        .expect("rustc");
    assert!(c.status.success(), "generated Rust does not compile:\n{}", String::from_utf8_lossy(&c.stderr));
    let r = Command::new(&bin).output().unwrap();
    assert!(r.status.success());
    String::from_utf8_lossy(&r.stdout).to_string()
}

/// Both engines print `want`, and the generated Rust carries no receiver on the associated function.
fn agree(src: &str, want: &str) -> String {
    let tmp = TempDir::new().unwrap();
    write_main(tmp.path(), src);
    let i = interpreted(tmp.path());
    assert_eq!(i.trim(), want, "interpreter");
    let c = compiled(tmp.path());
    assert_eq!(c.trim(), want, "compiled");
    emitted(tmp.path())
}

#[test]
fn a_required_trait_fn_without_self_is_static_on_both_engines() {
    let rs = agree(
        r#"
trait Maker { fn label() -> string }
struct Widget {}
impl Maker for Widget { fn label() -> string { "made" } }
fn main() { println(Widget::label()) }
"#,
        "made",
    );
    assert!(!rs.contains("fn label(&"), "no receiver on an associated function:\n{rs}");
}

#[test]
fn a_default_body_without_self_and_an_empty_impl_are_static_on_both_engines() {
    let rs = agree(
        r#"
trait Maker { fn label() -> string { "made" } }
struct Widget {}
impl Maker for Widget {}
fn main() { println(Widget::label()) }
"#,
        "made",
    );
    assert!(!rs.contains("fn label(&"), "no receiver on a default associated function:\n{rs}");
}

#[test]
fn a_trait_fn_with_parameters_and_no_self_is_static_on_both_engines() {
    let rs = agree(
        r#"
trait Maker { fn make(label: string) -> usize }
struct Widget {}
impl Maker for Widget { fn make(label: string) -> usize { label.len() } }
fn main() { println("${Widget::make("abcd")}") }
"#,
        "4",
    );
    assert!(!rs.contains("fn make(&"), "no receiver on an associated function with parameters:\n{rs}");
}

#[test]
fn self_path_call_inside_another_method_reaches_the_static_fn_on_both_engines() {
    let rs = agree(
        r#"
trait Maker {
    fn label() -> string
    fn describe(self) -> string
}
struct Widget {}
impl Maker for Widget {
    fn label() -> string { "made" }
    fn describe(self) -> string { Self::label() }
}
fn main() {
    let w = Widget {}
    println(w.describe())
}
"#,
        "made",
    );
    assert!(rs.contains("Self::label()"), "the `Self::` call keeps its path form:\n{rs}");
    assert!(!rs.contains("self.label()"), "an associated function is never called on `self`:\n{rs}");
}

#[test]
fn a_generic_t_path_call_reaches_the_static_fn_on_both_engines() {
    let rs = agree(
        r#"
trait Maker { fn label() -> string }
struct Widget {}
impl Maker for Widget { fn label() -> string { "made" } }
fn show<T: Maker>() -> string { T::label() }
fn main() { println(show::<Widget>()) }
"#,
        "made",
    );
    assert!(!rs.contains("fn label(&"), "no receiver on the trait's associated function:\n{rs}");
}

#[test]
fn a_trait_fn_that_writes_self_stays_an_instance_method_on_both_engines() {
    let rs = agree(
        r#"
trait Maker { fn label(self) -> string }
struct Widget {}
impl Maker for Widget { fn label(self) -> string { "made" } }
fn main() {
    let w = Widget {}
    println(w.label())
}
"#,
        "made",
    );
    assert!(rs.contains("fn label(&"), "an instance method keeps its receiver:\n{rs}");
}

fn check_json(src: &str) -> (bool, String) {
    let tmp = TempDir::new().unwrap();
    write_main(tmp.path(), src);
    let o = Command::new(WJ).args(["check", "--json"]).arg(tmp.path().join("main.wj")).output().expect("wj check");
    let text = format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    (o.status.success(), text)
}

#[test]
fn an_implementation_that_needs_self_under_a_trait_fn_without_self_is_wj0225() {
    let (ok, text) = check_json(
        r#"
trait Maker { fn label() -> string }
struct Widget { name: string }
impl Maker for Widget { fn label() -> string { self.name } }
fn main() { println(Widget::label()) }
"#,
    );
    assert!(!ok, "{text}");
    assert!(text.contains("WJ0225"), "{text}");
    assert!(text.contains("label"), "names the method:\n{text}");
    assert!(text.contains("write `self`"), "says to write `self` in the trait:\n{text}");
}

#[test]
fn an_implementation_that_reads_a_bare_field_under_a_trait_fn_without_self_is_wj0225() {
    let (ok, text) = check_json(
        r#"
trait Maker { fn label() -> string }
struct Widget { name: string }
impl Maker for Widget { fn label() -> string { name } }
fn main() { println(Widget::label()) }
"#,
    );
    assert!(!ok, "{text}");
    assert!(text.contains("WJ0225"), "{text}");
}

#[test]
fn a_default_body_that_uses_self_under_a_declaration_without_self_is_wj0225() {
    let (ok, text) = check_json(
        r#"
trait Maker { fn label() -> string { self.name() } fn name(self) -> string }
struct Widget {}
impl Maker for Widget { fn name(self) -> string { "w" } }
fn main() { println(Widget::label()) }
"#,
    );
    assert!(!ok, "{text}");
    assert!(text.contains("WJ0225"), "{text}");
}

#[test]
fn a_shadowing_local_or_parameter_is_not_a_field_use() {
    let (ok, text) = check_json(
        r#"
trait Maker { fn make(name: string) -> string }
struct Widget { name: string }
impl Maker for Widget { fn make(name: string) -> string { name } }
fn main() { println(Widget::make("w")) }
"#,
    );
    assert!(ok, "{text}");
    assert!(!text.contains("WJ0225"), "{text}");
}

#[test]
fn the_interpreter_refuses_an_instance_call_of_a_trait_fn_without_self() {
    let tmp = TempDir::new().unwrap();
    write_main(
        tmp.path(),
        r#"
trait Animal { fn speak() -> string }
struct Dog {}
impl Animal for Dog { fn speak() -> string { "woof" } }
fn main() {
    let d = Dog {}
    println(d.speak())
}
"#,
    );
    let o = Command::new(WJ)
        .args(["run", "--interpret", "--no-lint"])
        .arg(tmp.path().join("main.wj"))
        .output()
        .expect("wj run --interpret");
    let text = format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    assert!(!o.status.success(), "the interpreter ran an instance call of an associated function:\n{text}");
    assert!(text.contains("WJ0225"), "{text}");
    assert!(!text.contains("woof"), "{text}");
}
