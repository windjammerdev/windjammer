//! An interpreted script starts in the directory it was launched from.
//!
//! The interpreter anchors a project's relative paths at its manifest directory (here `scripts/wj`), so a script that
//! reads `changelog.d` or writes `out.json` would look under `scripts/wj` unless it moves to its launch directory
//! first (every script under `scripts/wj` does, from `PWD`). These tests run `changelog_collect.wj` from the
//! repository root and from another directory, and check that nothing is written into the sources.
//!
//! It uses packages from windjammer-ecosystem (`WJ_ECOSYSTEM`, or checked out at the repository root). Without it the
//! tests skip and say so, or fail when `WJ_REQUIRE_TOOLCHAINS` is set.
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::process::Command;

#[path = "common/scratch.rs"]
mod scratch;
use scratch::Scratch;

const WJ: &str = env!("CARGO_BIN_EXE_wj");

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn ecosystem() -> Option<PathBuf> {
    let dir = match std::env::var("WJ_ECOSYSTEM") {
        Ok(d) if !d.is_empty() => PathBuf::from(d),
        _ => root().join("windjammer-ecosystem"),
    };
    if dir.join("packages").is_dir() {
        return Some(dir);
    }
    let require = std::env::var("WJ_REQUIRE_TOOLCHAINS").map(|v| !v.is_empty() && v != "0").unwrap_or(false);
    assert!(!require, "windjammer-ecosystem is not available (set WJ_ECOSYSTEM) and WJ_REQUIRE_TOOLCHAINS is set");
    eprintln!("SKIPPED: windjammer-ecosystem is not available (set WJ_ECOSYSTEM)");
    None
}

fn collect(eco: &Path, cwd: &Path, args: &[&str]) -> (bool, String) {
    let out = Command::new(WJ)
        .args(["run", "--interpret", "--allow", &format!("fs.read={}/**", cwd.display())])
        .arg(root().join("scripts/wj/changelog_collect.wj"))
        .arg("--")
        .args(args)
        .env("WJ_ECOSYSTEM", eco)
        .env("PWD", cwd)
        .current_dir(cwd)
        .output()
        .unwrap();
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    (out.status.success(), text)
}

/// On the base this fails with "cannot read changelog.d": the script looked for the fragments under `scripts/wj`.
#[test]
fn changelog_check_reads_the_repository_from_its_root() {
    let Some(eco) = ecosystem() else { return };
    let (ok, text) = collect(&eco, &root(), &["--check"]);
    assert!(ok, "{text}");
    assert!(text.contains("fragment(s) valid"), "{text}");
}

/// A relative directory means the launch directory, and nothing lands in the script's own directory.
#[test]
fn a_relative_directory_means_the_launch_directory() {
    let Some(eco) = ecosystem() else { return };
    let work = Scratch::new("script-cwd");
    std::fs::create_dir_all(work.path().join("frags")).unwrap();
    let before: Vec<_> = std::fs::read_dir(root().join("scripts/wj")).unwrap().flatten().map(|e| e.file_name()).collect();
    let (ok, text) = collect(&eco, work.path(), &["--check", "frags"]);
    assert!(ok, "{text}");
    let after: Vec<_> = std::fs::read_dir(root().join("scripts/wj")).unwrap().flatten().map(|e| e.file_name()).collect();
    assert_eq!(before.len(), after.len(), "a run left a file in scripts/wj");
}
