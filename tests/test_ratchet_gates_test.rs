//! `scripts/wj/check_test_ratchet.wj` fails a run that only looks like known failures.
//!
//! The script runs from the repository checkout in a scratch tree with a fake `cargo` first on PATH. It uses packages from
//! windjammer-ecosystem (checked out or symlinked at the repository root, or named by WJ_ECOSYSTEM); without it the tests
//! skip and say so.
#![cfg(unix)]

#[path = "common/scratch.rs"]
mod scratch;

use scratch::Scratch;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

const WJ: &str = env!("CARGO_BIN_EXE_wj");

fn repo() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn ecosystem_present() -> bool {
    let present = repo().join("windjammer-ecosystem/packages").is_dir()
        || std::env::var_os("WJ_ECOSYSTEM").is_some_and(|d| Path::new(&d).join("packages").is_dir());
    if !present {
        eprintln!("SKIPPED: windjammer-ecosystem/ is not checked out at the repository root and WJ_ECOSYSTEM is not set");
    }
    present
}

// A fake `cargo`: `... -- --list` prints list.txt as `NAME: test`; any other call prints out.txt and exits with the code in
// code.txt. Each call appends its arguments to calls.txt.
const FAKE_CARGO: &str = r#"#!/bin/sh
d=$(dirname "$0")/..
echo "$*" >> "$d/calls.txt"
case " $* " in
*" --list "*) sed 's/$/: test/' "$d/list.txt"; exit 0 ;;
esac
cat "$d/out.txt"
exit "$(cat "$d/code.txt")"
"#;

struct World {
    dir: Scratch,
}

impl World {
    fn new(tag: &str, out: &str, code: i32, listed: &[&str], counts: &str) -> World {
        let dir = Scratch::new(tag);
        let write = |rel: &str, body: &str| {
            let p = dir.join(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, body).unwrap();
        };
        write("bin/cargo", FAKE_CARGO);
        fs::set_permissions(dir.join("bin/cargo"), fs::Permissions::from_mode(0o755)).unwrap();
        write("out.txt", out);
        write("code.txt", &code.to_string());
        write("list.txt", &listed.iter().map(|t| format!("{t}\n")).collect::<String>());
        write("calls.txt", "");
        write("Cargo.toml", "[package]\nname = \"fake\"\n\n[[test]]\nname = \"all\"\npath = \"tests/all.rs\"\n");
        write(".config/known-test-failures.txt", "# known\na_test::known\n");
        write(".config/test-module-counts.txt", counts);
        write("scripts/ci/shard.wj", &fs::read_to_string(repo().join("scripts/ci/shard.wj")).unwrap());
        World { dir }
    }

    fn ratchet(&self, args: &[&str]) -> (bool, String) {
        let root = self.dir.path();
        let grant = format!("{}/**", root.display());
        let path = format!("{}:{}", root.join("bin").display(), std::env::var("PATH").unwrap_or_default());
        let out = Command::new(WJ)
            .args(["run", "--allow", &format!("fs.read={grant}"), "--allow", &format!("fs.write={grant}")])
            .arg(repo().join("scripts/wj/check_test_ratchet.wj"))
            .args(args)
            .current_dir(root)
            .env("PATH", path)
            .env("TMPDIR", root)
            .env("WJ", WJ)
            .output()
            .unwrap();
        let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        (out.status.success(), text)
    }

    fn calls(&self) -> String {
        fs::read_to_string(self.dir.join("calls.txt")).unwrap()
    }
}

const KNOWN_ONLY: &str = "test a_test::x ... ok\ntest a_test::known ... FAILED\n\nfailures:\n    a_test::known\n\ntest result: FAILED. 1 passed; 1 failed; 0 ignored\n";

#[test]
fn a_target_that_does_not_build_fails_even_when_every_failure_is_known() {
    if !ecosystem_present() {
        return;
    }
    let out = format!("{KNOWN_ONLY}error: could not compile `fake` (test \"all_1\") due to 2 previous errors\n");
    let w = World::new("ratchet-build", &out, 101, &[], "a_test 2\n");
    let (ok, text) = w.ratchet(&["--no-fail-fast", "--test", "all", "--test", "all_1"]);
    assert!(!ok, "a target that did not compile must fail the ratchet:\n{text}");
    assert!(text.contains("did not build"), "the failure names the build:\n{text}");
}

#[test]
fn only_known_failures_pass_when_every_target_builds() {
    if !ecosystem_present() {
        return;
    }
    let w = World::new("ratchet-known", KNOWN_ONLY, 101, &[], "a_test 2\n");
    let (ok, text) = w.ratchet(&["--no-fail-fast", "--test", "all", "--test", "all_1"]);
    assert!(ok, "known failures alone hold the ratchet:\n{text}");
    assert!(!w.calls().contains("--list"), "a run that is not the whole suite does not list the targets:\n{}", w.calls());
}

#[test]
fn a_whole_suite_run_fails_when_a_module_lists_fewer_tests_than_its_baseline() {
    if !ecosystem_present() {
        return;
    }
    let pass = "test a_test::x ... ok\n\ntest result: ok. 1 passed; 0 failed; 0 ignored\n";
    let w = World::new("ratchet-shrunk", pass, 0, &["a_test::x"], "# baseline\na_test 2\n");
    let (ok, text) = w.ratchet(&["--release", "--no-fail-fast", "--test", "all*"]);
    assert!(!ok, "a module below its baseline must fail the whole-suite ratchet:\n{text}");
    assert!(text.contains("module a_test lists 1 tests, the baseline 2"), "the failure names the module:\n{text}");

    let held = World::new("ratchet-held", pass, 0, &["a_test::x"], "# baseline\na_test 1\n");
    let (ok, text) = held.ratchet(&["--release", "--no-fail-fast", "--test", "all*"]);
    assert!(ok, "a module at its baseline passes:\n{text}");
    assert!(held.calls().contains("--list"), "the whole-suite run listed the targets:\n{}", held.calls());
}

#[test]
fn a_filtered_run_skips_the_module_counts() {
    if !ecosystem_present() {
        return;
    }
    let pass = "test a_test::x ... ok\n\ntest result: ok. 1 passed; 0 failed; 0 ignored\n";
    let w = World::new("ratchet-filtered", pass, 0, &["a_test::x"], "# baseline\na_test 2\n");
    let (ok, text) = w.ratchet(&["--release", "--test", "all*", "--", "a_test::"]);
    assert!(ok, "a filtered run is not checked against the whole-suite counts:\n{text}");
}
