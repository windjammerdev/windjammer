#![cfg(any(
    not(any(
        feature = "parser_tests",
        feature = "analyzer_tests",
        feature = "codegen_tests",
        feature = "interpreter_tests",
        feature = "conformance_tests",
        feature = "integration_tests",
    )),
    feature = "integration_tests",
))]

//! `wj build <package dir>` must emit a crate Cargo can build: `Cargo.toml` with the crate root beside it.
//!
//! A package of two modules (`src/main.wj`, `src/limits.wj`) built by its directory was translated with the
//! directory itself as the source root, so the output mirrored `src/` (`build/src/main.rs`) and the manifest step,
//! which looks for `main.rs` / `lib.rs` at the top of the output, wrote no `Cargo.toml`; `cargo build` then failed.
//! Building `src/main.wj` worked. A package directory now builds its `src/`, as `wj run <dir>` does.

use std::fs;
use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

#[path = "common/test_utils.rs"]
mod test_utils;

fn package(files: &[(&str, &str)]) -> TempDir {
    let temp = TempDir::new().unwrap();
    fs::write(
        temp.path().join("wj.toml"),
        "[package]\nname = \"pkgdir\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    fs::create_dir_all(temp.path().join("src")).unwrap();
    for (name, text) in files {
        fs::write(temp.path().join("src").join(name), text).unwrap();
    }
    temp
}

fn build_dir(root: &Path) -> std::path::PathBuf {
    let out = root.join("build");
    let output = Command::new(test_utils::wj_binary())
        .args([
            "build",
            root.to_str().unwrap(),
            "--no-lint",
            "--no-cargo",
            "--output",
            out.to_str().unwrap(),
        ])
        .current_dir(root)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "wj build failed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    out
}

/// `wj build <package dir> --json` takes the same input as the plain build: its report path must not translate
/// the directory itself.
#[test]
#[cfg_attr(tarpaulin, ignore)]
fn json_build_of_a_package_dir_gets_cargo_toml_beside_its_crate_root() {
    let temp = package(&[
        (
            "main.wj",
            "use crate::limits::CAP\n\nfn main() {\n    println(\"{}\", CAP)\n}\n",
        ),
        ("limits.wj", "pub const CAP: int = 3\n"),
    ]);
    let root = temp.path();
    let out = root.join("build");
    let output = Command::new(test_utils::wj_binary())
        .args([
            "build",
            root.to_str().unwrap(),
            "--json",
            "--no-lint",
            "--no-cargo",
            "--output",
            out.to_str().unwrap(),
        ])
        .current_dir(root)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "wj build --json failed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        out.join("Cargo.toml").is_file() && out.join("main.rs").is_file(),
        "the JSON build must put Cargo.toml beside main.rs; output holds {:?}",
        listing(&out)
    );
}

/// What the output holds, for the failure message.
fn listing(dir: &Path) -> Vec<String> {
    let mut found = Vec::new();
    for entry in walkdir(dir) {
        found.push(entry.strip_prefix(dir).unwrap().display().to_string());
    }
    found.sort();
    found
}

fn walkdir(dir: &Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = entry.path();
        if p.is_dir() {
            out.extend(walkdir(&p));
        } else {
            out.push(p);
        }
    }
    out
}

#[test]
#[cfg_attr(tarpaulin, ignore)]
fn multi_module_package_dir_gets_cargo_toml_beside_its_crate_root() {
    let temp = package(&[
        (
            "main.wj",
            "use crate::limits::CAP\n\nfn main() {\n    println(\"{}\", CAP)\n}\n",
        ),
        ("limits.wj", "pub const CAP: int = 3\n"),
    ]);
    let out = build_dir(temp.path());
    let manifest = out.join("Cargo.toml");
    assert!(
        manifest.is_file(),
        "no Cargo.toml in the output; it holds {:?}",
        listing(&out)
    );
    assert!(
        out.join("main.rs").is_file(),
        "the crate root must sit beside Cargo.toml; output holds {:?}",
        listing(&out)
    );
    assert!(
        out.join("limits.rs").is_file(),
        "the module must sit beside main.rs; output holds {:?}",
        listing(&out)
    );
    let text = fs::read_to_string(&manifest).unwrap();
    assert!(
        text.contains("name = \"pkgdir\""),
        "the package keeps its wj.toml name:\n{text}"
    );
}

#[test]
#[cfg_attr(tarpaulin, ignore)]
fn one_module_package_dir_still_gets_cargo_toml() {
    let temp = package(&[("main.wj", "fn main() {\n    println(\"ok\")\n}\n")]);
    let out = build_dir(temp.path());
    assert!(
        out.join("Cargo.toml").is_file(),
        "no Cargo.toml in the output; it holds {:?}",
        listing(&out)
    );
    assert!(
        out.join("main.rs").is_file(),
        "output holds {:?}",
        listing(&out)
    );
}

/// A `match` on consts of another module, built by the package directory and run by Cargo: the compiled half of
/// the interpreter's const-pattern test, which needed this build to produce a crate.
#[test]
#[cfg_attr(tarpaulin, ignore)]
fn package_dir_build_runs_const_patterns_from_another_module() {
    let temp = package(&[
        (
            "limits.wj",
            "pub const LIMIT: int = 3\npub const CAP: int = 10\n",
        ),
        (
            "main.wj",
            r#"use crate::limits::LIMIT

fn imported(x: int) {
    match x {
        LIMIT => println("imported-limit"),
        _ => println("imported-other"),
    }
}

fn by_path(x: int) {
    match x {
        crate::limits::CAP => println("path-cap"),
        _ => println("path-other"),
    }
}

fn main() {
    imported(3)
    imported(5)
    by_path(10)
    by_path(3)
}
"#,
        ),
    ]);
    let out = build_dir(temp.path());
    let target = test_utils::cargo_build_generated(&out);
    let run = Command::new(target.join("debug").join("pkgdir"))
        .output()
        .expect("run the built program");
    assert!(
        run.status.success(),
        "compiled run failed:\n{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&run.stdout),
        "imported-limit\nimported-other\npath-cap\npath-other\n"
    );
}
