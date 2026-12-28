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
    feature = "integration_tests",
))]

//! Serde derives follow declarations across modules, not the file a type happens to sit in (ADR-0027).
//!
//! - `wj build src/main.wj` (a lone script with sibling modules) sees `std::json` project-wide, so a struct in a
//!   file without `use std::json` is derived exactly when the struct that holds it is
//!   (`src/compiler/serde_scope.rs`, wired in `compilation_pipeline.rs`).
//! - A type qualifies when every member does, as a fixed point over all modules, so mutually recursive types
//!   qualify together (`src/codegen/rust/trait_derivation.rs`). A member type is the declaration its module
//!   resolves (`src/module_system/type_declarations.rs`): two modules' `Config` are two types.
//! - An enum-only module gets its derives and the serde import together: the import follows the derives emitted
//!   (`program_generation.rs`).
//! - Typed JSON on a type holding a function member is `WJ0224` in `wj check`, `wj build` and `wj run --interpret`,
//!   never rustc's E0277 (`src/check/json_serde.rs`).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const WJ: &str = env!("CARGO_BIN_EXE_wj");

const MAIN_JSON: &str = "fn main() {\n    match json::parse(\"[1]\") {\n        Ok(v) => println(json::stringify(v)),\n        Err(e) => println(e),\n    }\n}\n";

fn project(files: &[(&str, &str)]) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join("src")).unwrap();
    for (name, text) in files {
        fs::write(dir.path().join("src").join(name), text).unwrap();
    }
    let main = dir.path().join("src/main.wj");
    (dir, main)
}

fn output(o: &std::process::Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
}

/// `wj build --no-cargo src/main.wj`: the generated Rust of every module, by module name.
fn transpile(files: &[(&str, &str)]) -> std::collections::BTreeMap<String, String> {
    let (dir, main) = project(files);
    let out_dir = dir.path().join("out");
    let o = Command::new(WJ).env("NO_COLOR", "1").args(["build", "--no-cargo"]).arg(&main).arg("-o").arg(&out_dir).output().unwrap();
    assert!(o.status.success(), "build failed:\n{}", output(&o));
    let mut found = std::collections::BTreeMap::new();
    collect(&out_dir, &mut found);
    found
}

fn collect(dir: &Path, found: &mut std::collections::BTreeMap<String, String>) {
    for e in fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            collect(&p, found);
        } else if p.extension().is_some_and(|x| x == "rs") {
            found.insert(p.file_stem().unwrap().to_string_lossy().to_string(), fs::read_to_string(&p).unwrap());
        }
    }
}

/// The `#[derive(..)]` line among the attributes directly above `pub struct <name>` or `pub enum <name>`, if any:
/// a type with no derive has none, and an earlier item's derive is never taken for it.
fn derive_of(src: &str, name: &str) -> Option<String> {
    let at = src.find(&format!("pub struct {name} ")).or_else(|| src.find(&format!("pub enum {name} "))).unwrap_or_else(|| panic!("no `{name}` in:\n{src}"));
    src[..at]
        .lines()
        .rev()
        .map(str::trim)
        .skip_while(|l| l.is_empty())
        .take_while(|l| l.starts_with("#[") || l.starts_with("///"))
        .find(|l| l.starts_with("#[derive("))
        .map(str::to_string)
}

fn has_serde(src: &str, name: &str) -> bool {
    derive_of(src, name).is_some_and(|d| d.contains("Serialize") && d.contains("Deserialize"))
}

/// Fails if the lone-script build stops seeing `std::json` project-wide: `Inner` sits in a file without
/// `use std::json`, so it gets no derive and `Outer` (which does) breaks rustc with E0277.
#[test]
fn field_type_in_a_file_without_json_is_derived_with_its_holder() {
    let inner = "pub struct Inner {\n    pub items: Vec<int>,\n}\n\nimpl Inner {\n    pub fn new() -> Inner {\n        Inner { items: [] }\n    }\n}\n";
    let main = format!("use std::json\nuse crate::inner::Inner\n\npub struct Outer {{\n    pub inner: Inner,\n}}\n\nimpl Outer {{\n    pub fn new() -> Outer {{\n        Outer {{ inner: Inner::new() }}\n    }}\n}}\n\n{MAIN_JSON}");
    let out = transpile(&[("main.wj", &main), ("inner.wj", inner)]);
    assert!(has_serde(&out["main"], "Outer"), "Outer must derive serde:\n{}", out["main"]);
    assert!(has_serde(&out["inner"], "Inner"), "Inner must derive serde with the struct that holds it:\n{}", out["inner"]);
    assert!(out["inner"].contains("use serde::{Serialize, Deserialize};"), "inner.rs must import what it derives:\n{}", out["inner"]);
}

/// Fails if a type met again during its own check is judged incapable (a visiting set that answers "no" on a
/// revisit): `A` holds `B` and `B` holds `A`, in two modules, and both qualify. It does not pin a depth limit: one
/// that answers "capable" at its limit passes here, and the cycle ends through the visiting set, not a depth.
#[test]
fn mutually_recursive_types_across_modules_qualify_together() {
    let a = "use crate::b::B\n\npub struct A {\n    pub name: string,\n    pub next: Option<B>,\n}\n";
    let b = "use crate::a::A\n\npub struct B {\n    pub items: Vec<A>,\n}\n";
    let main = format!("use std::json\nuse crate::a::A\nuse crate::b::B\n\npub struct Root {{\n    pub a: A,\n    pub b: B,\n}}\n\n{MAIN_JSON}");
    let out = transpile(&[("main.wj", &main), ("a.wj", a), ("b.wj", b)]);
    for (module, ty) in [("main", "Root"), ("a", "A"), ("b", "B")] {
        assert!(has_serde(&out[module], ty), "{ty} must derive serde:\n{}", out[module]);
    }
}

/// Fails if enums stop taking part in the project-wide flag or the import stops following the derives emitted: an
/// enum-only module next to a json-using file derives serde and must import it. The control (no json anywhere)
/// emits neither derive nor import.
#[test]
fn enum_only_module_gets_its_derives_and_import_together() {
    let shape = "pub enum Color {\n    Red,\n    Green,\n}\n";
    let main = format!("use std::json\nuse crate::shape::Color\n\npub struct Paint {{\n    pub color: Color,\n}}\n\n{MAIN_JSON}");
    let out = transpile(&[("main.wj", &main), ("shape.wj", shape)]);
    assert!(has_serde(&out["shape"], "Color"), "Color must derive serde:\n{}", out["shape"]);
    assert!(out["shape"].contains("use serde::{Serialize, Deserialize};"), "shape.rs must import what it derives:\n{}", out["shape"]);

    let plain_main = "use crate::shape::Color\n\npub struct Paint {\n    pub color: Color,\n}\n\nfn main() {\n    let p = Paint { color: Color::Red }\n    println(\"ok\")\n}\n";
    let control = transpile(&[("main.wj", plain_main), ("shape.wj", shape)]);
    for (module, src) in &control {
        assert!(!src.contains("Serialize") && !src.contains("serde"), "{module}.rs must have no serde without json:\n{src}");
    }
}

const NON_SERDE: &str = "use std::json\n\npub struct Handler {\n    pub name: string,\n    pub run: fn(int) -> int,\n}\n\npub struct Holder {\n    pub inner: Handler,\n}\n\nfn double(n: int) -> int {\n    n * 2\n}\n\nfn main() {\n    let h = Holder { inner: Handler { name: \"a\", run: double } }\n    match json.to_string(h) {\n        Ok(s) => println(s),\n        Err(e) => println(e),\n    }\n}\n";

/// Fails if the check is unwired or unregistered: json on a type holding a function (here through a second
/// struct) is `WJ0224` from `check`, `build` and the interpreter, and rustc never sees it.
#[test]
fn json_on_a_type_with_a_function_member_is_wj0224_everywhere() {
    let (dir, main) = project(&[("main.wj", NON_SERDE)]);
    let check = Command::new(WJ).env("NO_COLOR", "1").args(["check", "--json"]).arg(&main).output().unwrap();
    let t = output(&check);
    assert!(!check.status.success() && t.contains("\"code\": \"WJ0224\""), "wj check must report WJ0224:\n{t}");

    let out_dir = dir.path().join("out");
    let build = Command::new(WJ).env("NO_COLOR", "1").args(["build", "--no-cargo"]).arg(&main).arg("-o").arg(&out_dir).output().unwrap();
    let t = output(&build);
    assert!(!build.status.success() && t.contains("WJ0224") && !t.contains("E0277"), "wj build must stop with WJ0224:\n{t}");

    let run = Command::new(WJ).env("NO_COLOR", "1").args(["run", "--interpret"]).arg(&main).output().unwrap();
    let t = output(&run);
    assert!(!run.status.success() && t.contains("WJ0224"), "the interpreter must stop with WJ0224:\n{t}");
}

/// The same program with only encodable members passes `check`: the diagnostic is by declaration, not by use of json.
#[test]
fn json_on_a_type_of_plain_members_is_accepted() {
    let plain = NON_SERDE.replace("pub run: fn(int) -> int,", "pub retries: int,").replace("run: double", "retries: 2");
    let (_dir, main) = project(&[("main.wj", &plain)]);
    let check = Command::new(WJ).env("NO_COLOR", "1").args(["check"]).arg(&main).output().unwrap();
    let t = output(&check);
    assert!(!t.contains("WJ0224"), "plain members must not report WJ0224:\n{t}");
}

const HANDLER: &str = "pub struct Handler {\n    pub name: string,\n    pub run: fn(int) -> int,\n}\n\n";

/// Fails if a raw pointer is treated as encodable: `Ptrs` holds a `*const u8` and `Holder` holds `Ptrs`, so neither
/// derives serde (rustc would stop at `*const u8: Serialize`); `Plain` next to them still does.
#[test]
fn raw_pointer_member_blocks_the_serde_derive() {
    let main = format!("use std::json\n\npub struct Ptrs {{\n    pub name: string,\n    pub raw: *const u8,\n}}\n\npub struct Holder {{\n    pub inner: Ptrs,\n}}\n\npub struct Plain {{\n    pub name: string,\n}}\n\n{MAIN_JSON}");
    let out = transpile(&[("main.wj", &main)]);
    let src = &out["main"];
    assert!(!has_serde(src, "Ptrs"), "Ptrs holds a raw pointer, no serde:\n{src}");
    assert!(!has_serde(src, "Holder"), "Holder holds Ptrs, no serde:\n{src}");
    assert!(has_serde(src, "Plain"), "Plain must still derive serde:\n{src}");
}

/// Fails if `Result` is judged encodable without looking at its arguments: `Job` holds `Result<Handler, string>` and
/// `Handler` holds a function, so `Job` gets no serde derive; `Fine` holds `Result<int, string>` and does.
#[test]
fn result_member_is_judged_by_both_arguments() {
    let main = format!("use std::json\n\n{HANDLER}pub struct Job {{\n    pub outcome: Result<Handler, string>,\n}}\n\npub struct Fine {{\n    pub outcome: Result<int, string>,\n}}\n\n{MAIN_JSON}");
    let out = transpile(&[("main.wj", &main)]);
    let src = &out["main"];
    assert!(!has_serde(src, "Job"), "Job holds a Result of a function holder, no serde:\n{src}");
    assert!(has_serde(src, "Fine"), "Fine must derive serde:\n{src}");
}

/// Fails if WJ0224 reads the receiver `json` by name alone: a parameter or a local named `json` is the user's value,
/// its `to_string` is not the std call, and `Handler` passed to it is not typed JSON.
#[test]
fn a_local_or_parameter_named_json_is_not_the_std_module() {
    let src = format!(
        "use std::json\n\n{HANDLER}pub struct Printer {{\n    pub tag: string,\n}}\n\nimpl Printer {{\n    pub fn to_string(self, h: Handler) -> string {{\n        h.name\n    }}\n}}\n\nfn by_param(json: Printer, h: Handler) -> string {{\n    json.to_string(h)\n}}\n\nfn by_local(h: Handler) -> string {{\n    let json = Printer {{ tag: \"t\" }}\n    json.to_string(h)\n}}\n\n{MAIN_JSON}"
    );
    let (_dir, main) = project(&[("main.wj", &src)]);
    let check = Command::new(WJ).env("NO_COLOR", "1").args(["check"]).arg(&main).output().unwrap();
    let t = output(&check);
    assert!(!t.contains("WJ0224"), "a bound `json` must not report WJ0224:\n{t}");
}

/// The std call keeps reporting next to a function that binds `json`: exactly one WJ0224, from the std call.
#[test]
fn the_std_json_call_still_reports_beside_a_bound_json() {
    let src = format!(
        "use std::json\n\n{HANDLER}pub struct Printer {{\n    pub tag: string,\n}}\n\nimpl Printer {{\n    pub fn to_string(self, h: Handler) -> string {{\n        h.name\n    }}\n}}\n\nfn by_param(json: Printer, h: Handler) -> string {{\n    json.to_string(h)\n}}\n\nfn real(h: Handler) {{\n    match json.to_string(h) {{\n        Ok(s) => println(s),\n        Err(e) => println(e),\n    }}\n}}\n\n{MAIN_JSON}"
    );
    let (_dir, main) = project(&[("main.wj", &src)]);
    let check = Command::new(WJ).env("NO_COLOR", "1").args(["check", "--json"]).arg(&main).output().unwrap();
    let t = output(&check);
    assert_eq!(t.matches("\"code\": \"WJ0224\"").count(), 1, "exactly the std call must report WJ0224:\n{t}");
}

/// Fails if a holder's member type is found by its bare name: two modules each declare a `Config`, one holding a
/// function and one plain, and each holder imports one of them. The holder of the plain `Config` derives serde and
/// the holder of the other does not, whichever file is read first (the two layouts swap the files' names).
#[test]
fn two_modules_declaring_the_same_name_are_two_types() {
    let with_fn = "pub struct Config {\n    pub name: string,\n    pub run: fn(int) -> int,\n}\n";
    let plain = "pub struct Config {\n    pub name: string,\n}\n";
    for (fn_module, plain_module) in [("aa", "bb"), ("bb", "aa")] {
        let holders = format!("use crate::{plain_module}::Config\n\npub struct UsesPlain {{\n    pub config: Config,\n}}\n");
        let fn_holders = format!("use crate::{fn_module}::Config\n\npub struct UsesFn {{\n    pub config: Config,\n}}\n");
        let main = format!("use std::json\nuse crate::holders::UsesPlain\nuse crate::fn_holders::UsesFn\n\n{MAIN_JSON}");
        let out = transpile(&[
            ("main.wj", &main),
            (&format!("{fn_module}.wj"), with_fn),
            (&format!("{plain_module}.wj"), plain),
            ("holders.wj", &holders),
            ("fn_holders.wj", &fn_holders),
        ]);
        let layout = format!("function Config in {fn_module}, plain Config in {plain_module}");
        assert!(has_serde(&out["holders"], "UsesPlain"), "{layout}: UsesPlain holds the plain Config:\n{}", out["holders"]);
        assert!(!has_serde(&out["fn_holders"], "UsesFn"), "{layout}: UsesFn holds the Config with a function:\n{}", out["fn_holders"]);
        assert!(has_serde(&out[plain_module], "Config"), "{layout}: the plain Config derives serde:\n{}", out[plain_module]);
    }
}

/// Fails if `WJ0224` judges a type by its last segment wherever it comes from: `extlib::Handler` is another
/// crate's type, not the project's `Handler` (which holds a function), so only the json call on the project's type
/// reports.
#[test]
fn a_type_named_from_another_crate_is_not_the_project_type_of_that_name() {
    let main = "use std::json\n\npub struct Handler {\n    pub run: fn(int) -> int,\n}\n\nfn mine(h: Handler) {\n    match json.to_string(h) {\n        Ok(s) => println(s),\n        Err(e) => println(e),\n    }\n}\n\nfn theirs(h: extlib::Handler) {\n    match json.to_string(h) {\n        Ok(s) => println(s),\n        Err(e) => println(e),\n    }\n}\n\nfn main() {\n    println(\"ok\")\n}\n";
    let (_dir, main) = project(&[("main.wj", main)]);
    let check = Command::new(WJ).env("NO_COLOR", "1").args(["check", "--json"]).arg(&main).output().unwrap();
    let t = output(&check);
    assert_eq!(t.matches("\"code\": \"WJ0224\"").count(), 1, "only the project's Handler reports WJ0224:\n{t}");
}
