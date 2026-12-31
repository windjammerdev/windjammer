//! The repository's interpreted scripts resolve relative paths against the directory they were launched from.
//!
//! The manifests under `scripts/` (`scripts/wj`, `scripts/results`, `scripts/book`) set `[run] working-directory =
//! "launch"`, so a script reads `changelog.d` or writes `results/` where it was started, not in its own directory. The
//! launch directory comes from the operating system: a missing or stale `PWD` changes nothing. Each test runs a script
//! with `PWD` removed or pointing somewhere else.
//!
//! The changelog tests use packages from windjammer-ecosystem (`WJ_ECOSYSTEM`, or checked out at the repository
//! root). Without it they skip and say so, or fail when `WJ_REQUIRE_TOOLCHAINS` is set. The results test needs `git`
//! and `sh` (the script starts `sh -c "git ..."` to check the commit); without them it skips the same way.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

#[path = "common/scratch.rs"]
mod scratch;
use scratch::Scratch;

const WJ: &str = env!("CARGO_BIN_EXE_wj");

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn required() -> bool {
    std::env::var("WJ_REQUIRE_TOOLCHAINS")
        .map(|v| !v.is_empty() && v != "0")
        .unwrap_or(false)
}

/// A missing prerequisite: a skip that says so, or a failure when `WJ_REQUIRE_TOOLCHAINS` is set.
fn skip(what: &str) {
    assert!(
        !required(),
        "{what} is not available and WJ_REQUIRE_TOOLCHAINS is set"
    );
    eprintln!("SKIPPED: {what} is not available");
}

fn ecosystem() -> Option<PathBuf> {
    let dir = match std::env::var("WJ_ECOSYSTEM") {
        Ok(d) if !d.is_empty() => PathBuf::from(d),
        _ => root().join("windjammer-ecosystem"),
    };
    if dir.join("packages").is_dir() {
        return Some(dir);
    }
    skip("windjammer-ecosystem (set WJ_ECOSYSTEM)");
    None
}

fn text(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

/// `wj run --interpret <script> -- <args>` started in `cwd`, with `PWD` removed (`None`) or set to `pwd`.
fn script(
    script: &Path,
    cwd: &Path,
    pwd: Option<&Path>,
    args: &[&str],
    eco: Option<&Path>,
) -> Output {
    let mut c = Command::new(WJ);
    c.args(["run", "--interpret"])
        .arg(script)
        .arg("--")
        .args(args)
        .current_dir(cwd)
        .env_remove("WJ_CAPS");
    match pwd {
        Some(p) => c.env("PWD", p),
        None => c.env_remove("PWD"),
    };
    if let Some(e) = eco {
        c.env("WJ_ECOSYSTEM", e);
    }
    c.output().unwrap()
}

fn entries(dir: &Path) -> Vec<std::ffi::OsString> {
    let mut v: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name())
        .collect();
    v.sort();
    v
}

/// From the repository root with `PWD` naming another directory (what `Command::current_dir` leaves behind): the
/// script reads the root's `changelog.d`. On the base it fails with "cannot read changelog.d": the run anchored at
/// `scripts/wj`.
#[test]
fn changelog_check_reads_the_launch_directory_with_a_stale_pwd() {
    let Some(eco) = ecosystem() else { return };
    let elsewhere = Scratch::new("script-cwd-pwd");
    let out = script(
        &root().join("scripts/wj/changelog_collect.wj"),
        &root(),
        Some(elsewhere.path()),
        &["--check"],
        Some(&eco),
    );
    assert!(out.status.success(), "{}", text(&out));
    assert!(text(&out).contains("fragment(s) valid"), "{}", text(&out));
}

/// From a scratch directory with no `PWD`: a relative directory argument means the scratch directory, and nothing
/// lands in the script's own directory. On the base `frags` resolves under `scripts/wj` and the check cannot read it.
#[test]
fn a_relative_directory_means_the_launch_directory_without_pwd() {
    let Some(eco) = ecosystem() else { return };
    let work = Scratch::new("script-cwd");
    std::fs::create_dir_all(work.path().join("frags")).unwrap();
    let before = entries(&root().join("scripts/wj"));
    let out = script(
        &root().join("scripts/wj/changelog_collect.wj"),
        work.path(),
        None,
        &["--check", "frags"],
        Some(&eco),
    );
    assert!(out.status.success(), "{}", text(&out));
    assert_eq!(
        before,
        entries(&root().join("scripts/wj")),
        "a run left a file in scripts/wj"
    );
}

fn git(dir: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.com",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .current_dir(dir)
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// `results_write.wj` run from the root of a repository writes `results/<name>.json` there, inside its own grant
/// (`../../results`). The script and its manifest are copied into a scratch repository so the run writes nothing in
/// this checkout. On the base the default `--out results` resolves under `scripts/results`, so the file lands at
/// `scripts/results/results/probe.json` and not at the root.
#[test]
fn results_write_from_a_repository_root_writes_there() {
    let repo = Scratch::new("script-cwd-results");
    let sh_ok = Command::new("sh")
        .args(["-c", "exit 0"])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    if !sh_ok || git(repo.path(), &["init", "-q"]).is_none() {
        return skip("sh and git");
    }
    let dir = repo.path().join("scripts/results");
    std::fs::create_dir_all(&dir).unwrap();
    for f in ["wj.toml", "results_write.wj"] {
        std::fs::copy(root().join("scripts/results").join(f), dir.join(f)).unwrap();
    }
    git(
        repo.path(),
        &["commit", "-q", "--allow-empty", "-m", "base"],
    )
    .expect("git commit");
    let sha = git(repo.path(), &["rev-parse", "HEAD"]).expect("git rev-parse");
    let out = script(
        &dir.join("results_write.wj"),
        repo.path(),
        None,
        &["probe", "k=1", "--now", "0", "--commit", &sha],
        None,
    );
    assert!(out.status.success(), "{}", text(&out));
    let written = std::fs::read_to_string(repo.path().join("results/probe.json"))
        .unwrap_or_else(|e| panic!("results/probe.json: {e}\n{}", text(&out)));
    assert!(
        written.contains("\"k\": 1") && written.contains(&sha),
        "{written}"
    );
    assert!(
        !dir.join("results").exists(),
        "nothing under scripts/results"
    );
}

/// A failed lookup or an empty selection must never print a parity certificate.
#[cfg(unix)]
#[test]
fn heuristic_parity_requires_real_sections() {
    let producer = root().join("scripts/results/interp_results.wj");
    let empty = Scratch::new("heuristics-empty");
    for (cwd, dir, diagnostic) in [
        (root(), "src/not-a-counted-directory", "no file sections"),
        (
            empty.path().to_owned(),
            "src/ir",
            "cannot read heuristic allowlist",
        ),
    ] {
        let out = script(
            &producer,
            &cwd,
            Some(&root()),
            &["heuristics", "--parity", "--dir", dir],
            None,
        );
        let log = text(&out);
        assert!(!out.status.success(), "{log}");
        assert!(log.contains(diagnostic), "{log}");
        assert!(!log.contains("parity OK"), "{log}");
    }
}

/// A single measured site passes only with its exact count, even with a stale PWD.
#[cfg(unix)]
#[test]
fn heuristic_parity_compares_the_launch_tree() {
    let scratch = Scratch::new("heuristic-parity");
    let dir = scratch.path();
    for sub in ["scripts/ci", "docs/heuristic-allowlist.d", "src/ir", "std"] {
        std::fs::create_dir_all(dir.join(sub)).unwrap();
    }
    let cat = "scripts/ci/frag_cat.sh";
    std::fs::copy(root().join(cat), dir.join(cat)).unwrap();
    let input = dir.join("src/ir/example.rs");
    std::fs::write(&input, "fn legacy_example() {}\n").unwrap();
    let row = dir.join("docs/heuristic-allowlist.d/example.toml");
    std::fs::write(&row, "fallback_legacy.\"src/ir/example.rs\" = 1\n").unwrap();
    let check = || {
        script(
            &root().join("scripts/results/interp_results.wj"),
            dir,
            Some(&root()),
            &["heuristics", "--parity", "--dir", "src/ir"],
            None,
        )
    };
    let ok = check();
    assert!(
        ok.status.success() && text(&ok).contains("parity OK: 1 file sections"),
        "{}",
        text(&ok)
    );
    std::fs::write(&input, "fn example() {}\n").unwrap();
    let stale = check();
    assert!(
        !stale.status.success() && text(&stale).contains("scanned 0, allowlist 1"),
        "{}",
        text(&stale)
    );
}
