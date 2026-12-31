//! `scripts/wj/target_tiers.wj` compares every backend with the interpreter's run of the same program. Its selftest judges
//! planted runs; the other test gives it a program with no written expectation and a compiler whose JavaScript is wrong.
//!
//! The script uses packages from windjammer-ecosystem (`WJ_ECOSYSTEM`, or checked out at the repository root). Without it the
//! tests skip and say so, or fail when `WJ_REQUIRE_TOOLCHAINS` is set.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

#[path = "common/scratch.rs"]
mod scratch;
use scratch::Scratch;

const WJ: &str = env!("CARGO_BIN_EXE_wj");

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// `None` prints why the test is skipped, or fails it when the toolchains are required.
fn required<T>(found: Option<T>, what: &str) -> Option<T> {
    if found.is_none() {
        let require =
            std::env::var("WJ_REQUIRE_TOOLCHAINS").is_ok_and(|v| !v.is_empty() && v != "0");
        assert!(
            !require,
            "{what} is not available and WJ_REQUIRE_TOOLCHAINS is set"
        );
        eprintln!("SKIPPED: {what} is not available");
    }
    found
}

fn ecosystem() -> Option<PathBuf> {
    let dir = match std::env::var("WJ_ECOSYSTEM") {
        Ok(d) if !d.is_empty() => PathBuf::from(d),
        _ => root().join("windjammer-ecosystem"),
    };
    required(
        dir.join("packages").is_dir().then_some(dir),
        "windjammer-ecosystem (set WJ_ECOSYSTEM)",
    )
}

fn script(eco: &Path, dir: &Path, args: &[&str]) -> (bool, String) {
    let out = Command::new(WJ)
        .args(["run", "--interpret", "scripts/wj/target_tiers.wj"])
        .args(args)
        .env("WJ_ECOSYSTEM", eco)
        .current_dir(dir)
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    (out.status.success(), text)
}

#[test]
fn the_selftest_judges_planted_runs() {
    let Some(eco) = ecosystem() else { return };
    let (ok, text) = script(&eco, &root(), &["--selftest"]);
    assert!(ok && text.contains("judged correctly"), "{text}");
}

/// A copy of the script in a tree of its own, with one conformance program. `wj.toml` is at the top, so relative paths mean
/// that tree whether a script starts beside its `wj.toml` or where it was launched.
fn tree_with(program: &str) -> Scratch {
    let tree = Scratch::new("target-tiers");
    for dir in ["scripts/wj", "tests/conformance", "tests/spec", "docs"] {
        std::fs::create_dir_all(tree.join(dir)).unwrap();
    }
    std::fs::copy(
        root().join("scripts/wj/target_tiers.wj"),
        tree.join("scripts/wj/target_tiers.wj"),
    )
    .unwrap();
    std::fs::copy(root().join("scripts/wj/wj.toml"), tree.join("wj.toml")).unwrap();
    std::fs::write(tree.join("tests/conformance/half.wj"), program).unwrap();
    tree
}

/// A `wj` that builds JavaScript in which `n / 2n` became `n / 3n`, and does everything else like the real one.
fn wj_with_wrong_javascript(dir: &Path) -> PathBuf {
    let path = dir.join("wj-wrong-javascript");
    let script = format!(
        "#!/bin/sh\n'{WJ}' \"$@\" || exit $?\n[ \"$1\" = build ] || exit 0\nwhile [ $# -gt 1 ]; do [ \"$1\" = -o ] && out=$2; shift; done\nsed 's/2n/3n/' \"$out/main.mjs\" > \"$out/m\" && mv \"$out/m\" \"$out/main.mjs\"\n"
    );
    std::fs::write(&path, script).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

fn recorded(tree: &Path) -> String {
    let rows = std::fs::read_to_string(tree.join("tests/conformance/backend_results.tsv")).unwrap();
    rows.lines()
        .filter(|l| l.starts_with("javascript\t") || l.starts_with("interpreter\t"))
        .collect::<Vec<_>>()
        .join("\n")
}

const HALF: &str = "fn half(n: int) -> int {\n    n / 2\n}\n\nfn main() {\n    println(\"half: ${half(84)}\")\n}\n";

#[test]
fn a_wrong_backend_is_caught_without_a_written_expectation() {
    let Some(eco) = ecosystem() else { return };
    let node = Command::new("node").arg("--version").output().ok();
    if required(node, "node").is_none() {
        return;
    }
    let tree = tree_with(&format!("// reference: interpreter\n{HALF}"));
    let backends = ["--backend", "javascript", "--backend", "interpreter"];

    let (_, text) = script(&eco, tree.path(), &[&["run", WJ], &backends[..]].concat());
    assert_eq!(
        recorded(tree.path()),
        "javascript\tconformance\thalf\tpass\ninterpreter\tconformance\thalf\tpass",
        "{text}"
    );

    let wrong = wj_with_wrong_javascript(tree.path());
    let (ok, text) = script(
        &eco,
        tree.path(),
        &[&["run", wrong.to_str().unwrap()], &backends[..]].concat(),
    );
    assert_eq!(
        recorded(tree.path()),
        "javascript\tconformance\thalf\tfail\ninterpreter\tconformance\thalf\tpass",
        "{text}"
    );
    assert!(
        !ok,
        "a failure that the ledger does not list fails the run: {text}"
    );
    let why = std::fs::read_to_string(tree.join("target/wj-tiers-details.tsv")).unwrap();
    assert!(why.contains("got `half: 28`, wanted `half: 42`"), "{why}");
}

/// A program that forgot its expectation is a problem to report, not a program that passes.
#[test]
fn a_program_without_any_reference_is_reported() {
    let Some(eco) = ecosystem() else { return };
    let tree = tree_with(HALF);
    let (ok, text) = script(&eco, tree.path(), &["check"]);
    assert!(
        !ok && text.contains("half.wj has no `// EXPECTED OUTPUT:` block"),
        "{text}"
    );
}
