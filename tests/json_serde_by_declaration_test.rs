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
//!   qualify together (`src/codegen/rust/trait_derivation.rs`).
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

/// The `#[derive(..)]` line that heads `pub struct <name>` or `pub enum <name>`.
fn derive_of(src: &str, name: &str) -> String {
    let at = src.find(&format!("pub struct {name} ")).or_else(|| src.find(&format!("pub enum {name} "))).unwrap_or_else(|| panic!("no `{name}` in:\n{src}"));
    let head = &src[..at];
    let start = head.rfind("#[derive(").unwrap_or_else(|| panic!("no derive before `{name}` in:\n{src}"));
    head[start..].lines().next().unwrap().to_string()
}

fn has_serde(src: &str, name: &str) -> bool {
    let d = derive_of(src, name);
    d.contains("Serialize") && d.contains("Deserialize")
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

/// Fails if the capability check goes back to a depth limit or to judging a type met again as incapable: `A` holds
/// `B` and `B` holds `A`, in two modules, and both qualify.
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
