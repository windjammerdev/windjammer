//! A fully qualified `std::<module>::f(...)` in expression position (`match std::encoding::utf8_decode(b)`,
//! `let x = std::math::sqrt(9.0)`, `?`, `??`, call arguments, nested calls) compiles to the runtime item that
//! `use std::<module>` imports, and the compiled program prints what the interpreter prints.
//! Before the fix the path was emitted verbatim and rustc failed with `cannot find encoding in std`.
//! Slow: builds the runtime once per target dir.

#[path = "common/scratch.rs"]
mod scratch;
use scratch::Scratch;
use std::path::{Path, PathBuf};
use std::process::Command;

fn expected(src: &str) -> String {
    src.lines()
        .filter_map(|l| l.strip_prefix("// expect: "))
        .map(|l| format!("{l}\n"))
        .collect()
}

fn shared_target() -> PathBuf {
    std::env::var_os("WJ_FQ_STD_PATH_TEST_TARGET")
        .map(PathBuf::from)
        .unwrap_or_else(|| scratch::shared_cache_dir("fq-std-path-target"))
}

#[test]
fn fq_std_paths_are_the_same_interpreted_and_compiled() {
    let p =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fq_std_path_programs/fq_std_paths.wj");
    let src = std::fs::read_to_string(&p).unwrap();
    let want = expected(&src);
    assert!(
        !src.lines().any(|l| l.trim_start().starts_with("use std::")),
        "the program must not import std modules: every call is written fully qualified"
    );
    assert_eq!(want.lines().count(), 7, "expectations:\n{want}");
    let wj = env!("CARGO_BIN_EXE_wj");

    let interp = Command::new(wj)
        .args(["run", "--interpret"])
        .arg(&p)
        .output()
        .unwrap();
    assert!(
        interp.status.success(),
        "interpreter failed: {}",
        String::from_utf8_lossy(&interp.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&interp.stdout), want, "interpreter");

    let out = Scratch::new("fq-std-path");
    let st = Command::new(wj)
        .args(["build", "--no-cargo", "--no-lint", "-o"])
        .arg(&out)
        .arg(&p)
        .output()
        .unwrap();
    assert!(
        st.status.success(),
        "wj build failed: {}",
        String::from_utf8_lossy(&st.stderr)
    );
    let run = Command::new("cargo")
        .args(["run", "-q"])
        .current_dir(&out)
        .env("CARGO_TARGET_DIR", shared_target())
        .output()
        .unwrap();
    assert!(
        run.status.success(),
        "generated program failed: {}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&run.stdout), want, "compiled");
}
