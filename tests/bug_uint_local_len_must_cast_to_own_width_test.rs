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

//! A `len()` stored in a declared integer local is cast to the local's own width. `uint` is `u64` in
//! the generated Rust, so `let count: uint = raw.len()` must not become `(raw.len() as u64) as u32`,
//! which rustc refuses. `int`, `u32` and `usize` locals are guards: they already compiled.

use std::fs;
use std::process::Command;
use tempfile::TempDir;

const UINT_SRC: &str = r#"
pub fn count_uint(raw: string) -> uint {
    let n_uint: uint = raw.len()
    n_uint
}
"#;

/// Guards: these locals already took `len()` at their own widths. Built apart from `UINT_SRC`, so rustc's check of
/// them does not depend on the fix.
const GUARD_SRC: &str = r#"
pub fn count_int(raw: string) -> int {
    let n_int: int = raw.len()
    n_int
}

pub fn count_u32(raw: string) -> int {
    let n_u32: u32 = raw.len()
    n_u32 as int
}

pub fn count_usize(raw: string) -> usize {
    let n_usize: usize = raw.len()
    n_usize
}
"#;

/// The generated Rust of `src`, and rustc's type-check of it (`Err` holds rustc's errors).
fn build_and_typecheck(src: &str) -> (String, Result<(), String>) {
    let dir = TempDir::new().expect("tempdir");
    let wj = dir.path().join("lens.wj");
    let out = dir.path().join("out");
    fs::write(&wj, src).expect("write source");
    let build = Command::new(env!("CARGO_BIN_EXE_wj"))
        .args([
            "build",
            wj.to_str().unwrap(),
            "-o",
            out.to_str().unwrap(),
            "--no-cargo",
        ])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .expect("run wj");
    assert!(
        build.status.success(),
        "wj build failed:\n{}",
        String::from_utf8_lossy(&build.stderr)
    );
    let rs_path = out.join("lens.rs");
    let rs = fs::read_to_string(&rs_path).expect("generated lens.rs");
    let check = Command::new("rustc")
        .args([
            "--edition",
            "2021",
            "--crate-type=lib",
            "--emit=metadata",
            "--out-dir",
        ])
        .arg(dir.path().join("rustc_out"))
        .arg(&rs_path)
        .output()
        .expect("run rustc");
    let typed = if check.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&check.stderr).into_owned())
    };
    (rs, typed)
}

#[test]
fn uint_local_from_len_casts_to_u64_only() {
    let (rs, typed) = build_and_typecheck(UINT_SRC);
    assert!(
        rs.contains("let n_uint: u64 = (raw.len() as u64);"),
        "a `uint` local takes `len()` at its own width (u64), with no second cast:\n{rs}"
    );
    assert!(
        !rs.contains("as u64) as u32"),
        "no narrowing cast after the widening one:\n{rs}"
    );
    if let Err(e) = typed {
        panic!("rustc refuses the generated Rust:\n{e}\n{rs}");
    }
}

#[test]
fn int_u32_and_usize_locals_from_len_keep_their_widths() {
    let (rs, typed) = build_and_typecheck(GUARD_SRC);
    assert!(
        rs.contains("let n_int: i64 = (raw.len() as i64);"),
        "`int` local:\n{rs}"
    );
    assert!(
        rs.contains("let n_u32: u32 = (raw.len() as u32);"),
        "`u32` local:\n{rs}"
    );
    assert!(
        rs.contains("let n_usize: usize = raw.len();"),
        "`usize` local takes `len()` as is:\n{rs}"
    );
    if let Err(e) = typed {
        panic!("rustc refuses the generated Rust:\n{e}\n{rs}");
    }
}
