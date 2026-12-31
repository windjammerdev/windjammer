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

//! `wj test` (compiled) must give type inference the same library signatures `wj build` gives it, for a crate
//! whose root `lib.rs` is `include!("gen/mod.rs")` (the library's `metadata.json` lives in `gen/`, not beside
//! `lib.rs`).
//!
//! Needs cargo (builds a library and a harness crate), so it runs in CI, not in a no-cargo sandbox.
//!
//! Red before the fix: the test file compiled without the library's field types, so `hits > 0` with
//! `hits: u64` became `hits > 0_i64` and rustc failed with E0308.
//!
//! Must-fail mutants:
//! - `resolve_prebuilt_library` keeps the crate root as the metadata dir (E0308 from `0_i64`).
//! - The shared search order tries the root before `gen/` or skips `gen/`.

use std::fs;
use std::process::Command;
use tempfile::TempDir;

#[test]
fn wj_test_reads_library_metadata_from_gen_for_include_layout() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let src = root.join("src");
    fs::create_dir_all(&src).unwrap();
    fs::write(
        root.join("wj.toml"),
        "[package]\nname = \"windowed\"\nversion = \"0.1.0\"\nedition = \"2025\"\n\n[lib]\n",
    )
    .unwrap();
    fs::write(
        root.join("Cargo.toml"),
        "[package]\nname = \"windowed\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[lib]\npath = \"lib.rs\"\n",
    )
    .unwrap();
    fs::write(root.join("lib.rs"), "include!(\"gen/mod.rs\");\n").unwrap();
    fs::write(
        src.join("item.wj"),
        "pub struct Window { pub lo: u64, pub hi: u64 }\npub fn window(n: u64) -> Window { Window { lo: 0, hi: n } }\n",
    )
    .unwrap();
    fs::write(
        src.join("item_test.wj"),
        "use crate::item::window\n\npub fn test_count() {\n    let w = window(3)\n    let mut hits: u64 = 0\n    while hits < w.hi { hits = hits + 1 }\n    if hits > 0 { assert(w.lo <= hits, \"lo\") }\n}\n",
    )
    .unwrap();

    let wj = env!("CARGO_BIN_EXE_wj");
    let gen = root.join("gen");
    let build = Command::new(wj)
        .current_dir(root)
        .args([
            "build",
            "src",
            "--library",
            "--module-file",
            "-o",
            gen.to_str().unwrap(),
            "--no-cargo",
        ])
        .output()
        .expect("wj build");
    assert!(
        build.status.success(),
        "prebuild failed:\n{}{}",
        String::from_utf8_lossy(&build.stdout),
        String::from_utf8_lossy(&build.stderr)
    );
    assert!(
        gen.join("metadata.json").is_file(),
        "the library build must write gen/metadata.json"
    );
    assert!(
        !root.join("metadata.json").exists(),
        "the layout under test keeps metadata only in gen/"
    );

    let out = Command::new(wj)
        .current_dir(root)
        .args(["test", "--no-runtime-copy"])
        .output()
        .expect("wj test");
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        out.status.success() && !combined.contains("E0308"),
        "wj test must type the test's literals from the library metadata in gen/:\n{combined}"
    );
}
