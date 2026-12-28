#![cfg(any(
    not(any(
        feature = "parser_tests",
        feature = "analyzer_tests",
        feature = "codegen_tests",
        feature = "interpreter_tests",
        feature = "conformance_tests",
        feature = "integration_tests",
    )),
    feature = "interpreter_tests",
))]

//! `windjammer-runtime` with its default features must check for wasm32-unknown-unknown. Its network and database
//! stack (tokio with `net`, hence mio; sqlx; axum; jsonwebtoken) is a host-only dependency table and the modules that
//! use it are cfg-gated off on wasm32, and the library's `getrandom` has its `js` feature for that target. A
//! dependency added back to the plain `[dependencies]` table, or a module used without its gate, breaks this check
//! (and the browser build) while every native build stays green.
//!
//! The check needs the wasm32-unknown-unknown target; where it is not installed the test prints why and returns
//! (`rustup target add wasm32-unknown-unknown` to run it). With WJ_REQUIRE_WASM32 set (the Linux CI leg) a missing
//! target fails the test instead.

use std::path::Path;
use std::process::Command;

fn wasm32_installed() -> bool {
    Command::new("rustc")
        .args([
            "--print",
            "target-libdir",
            "--target",
            "wasm32-unknown-unknown",
        ])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .is_some_and(|o| Path::new(String::from_utf8_lossy(&o.stdout).trim()).is_dir())
}

#[test]
fn the_runtime_checks_for_wasm32_with_default_features() {
    if !wasm32_installed() {
        assert!(
            std::env::var_os("WJ_REQUIRE_WASM32").is_none(),
            "WJ_REQUIRE_WASM32 is set but the wasm32-unknown-unknown target is not installed: the wasm32 dependency gate cannot run"
        );
        eprintln!(
            "\n!!!!!! SKIPPED !!!!!! the_runtime_checks_for_wasm32_with_default_features: the wasm32-unknown-unknown target is not \
             installed (rustup target add wasm32-unknown-unknown); the wasm32 dependency gate did NOT run\n"
        );
        return;
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let out = Command::new("cargo")
        .args([
            "check",
            "--quiet",
            "--target",
            "wasm32-unknown-unknown",
            "-p",
            "windjammer-runtime",
            "--lib",
            "--manifest-path",
        ])
        .arg(root.join("Cargo.toml"))
        // a target directory of its own: this check never waits on, or invalidates, the build that runs the tests
        .env(
            "CARGO_TARGET_DIR",
            Path::new(env!("CARGO_TARGET_TMPDIR")).join("wasm32-runtime-check"),
        )
        .output()
        .expect("run cargo check");
    assert!(
        out.status.success(),
        "windjammer-runtime does not check for wasm32-unknown-unknown with its default features:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
}
