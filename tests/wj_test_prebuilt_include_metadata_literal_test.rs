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

//! `wj test` on a crate whose root `lib.rs` is `include!("gen/mod.rs");` (the generated tree
//! and its `metadata.json` live in `gen/`) must type `@test` literals by the library's declared
//! field and parameter types: `Op { key: [1], kind: 3 }` against `key: Vec<u8>, kind: u8` is
//! `vec![1_u8]` / `3_u8`, never `1_i64`.
//!
//! Before the fix the harness read signatures from the crate root, which holds no
//! `metadata.json`, so every literal defaulted to i64 and cargo failed with E0308.

use std::fs;
use std::process::Command;
use tempfile::TempDir;

#[test]
fn wj_test_types_literals_from_metadata_of_included_generated_tree() {
    let tmp = TempDir::new().unwrap();
    let project = tmp.path().join("incl_meta");
    let root = project.as_path();
    let src = root.join("src");
    fs::create_dir_all(&src).unwrap();
    fs::write(
        root.join("wj.toml"),
        "[package]\nname = \"incl_meta\"\nversion = \"0.1.0\"\n\n[lib]\n\n[dependencies]\n",
    )
    .unwrap();
    fs::write(
        root.join("Cargo.toml"),
        "[package]\nname = \"incl_meta\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[lib]\nname = \"incl_meta\"\npath = \"lib.rs\"\n",
    )
    .unwrap();
    fs::write(root.join("lib.rs"), "include!(\"gen/mod.rs\");\n").unwrap();
    fs::write(src.join("mod.wj"), "pub mod store\n").unwrap();
    fs::write(
        src.join("store.wj"),
        r#"pub struct Op {
    pub key: Vec<u8>,
    pub kind: u8,
}

pub fn weight(op: Op) -> u64 {
    op.key.len() as u64 + op.kind as u64
}
"#,
    )
    .unwrap();

    let wj = env!("CARGO_BIN_EXE_wj");
    let gen = root.join("gen");
    let build_out = Command::new(wj)
        .current_dir(root)
        .args([
            "build",
            "src",
            "-o",
            gen.to_str().unwrap(),
            "--library",
            "--module-file",
            "--no-cargo",
            "--no-generate-cargo-toml",
            "--no-lint",
        ])
        .output()
        .expect("wj build");
    assert!(
        build_out.status.success(),
        "prebuild failed:\n{}{}",
        String::from_utf8_lossy(&build_out.stdout),
        String::from_utf8_lossy(&build_out.stderr)
    );
    assert!(gen.join("metadata.json").is_file(), "library metadata lands in gen/");

    fs::write(
        src.join("store_test.wj"),
        r#"use crate::store::Op
use crate::store::weight

@test
fn weight_counts_key_and_kind() {
    assert_eq(weight(Op { key: [1, 2], kind: 3 }), 5)
}
"#,
    )
    .unwrap();

    let test_out = Command::new(wj)
        .current_dir(root)
        .args(["test", "--no-runtime-copy"])
        .output()
        .expect("wj test");
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&test_out.stdout),
        String::from_utf8_lossy(&test_out.stderr)
    );
    assert!(
        test_out.status.success(),
        "literals must take the declared u8 field types (no 1_i64):\n{combined}"
    );
    assert!(combined.contains("weight_counts_key_and_kind"), "expected the test to run:\n{combined}");
}
