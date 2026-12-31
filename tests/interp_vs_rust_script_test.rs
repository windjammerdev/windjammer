//! `scripts/wj/interp_vs_rust.wj --selftest`: the measurement arithmetic, the protocol's checks, the figure check (values.*,
//! classes.*, per-workload percents re-derived from the recorded runs) and the exit-code contract of `--replay` (0 met, 3 ladder
//! missed, 1 not judged), `--verdict` and `--compare`, the last through the real `wj run --interpret ... -- --replay FILE`
//! process on generated files. The planted rows (`--fixture`) go through main() itself, one test each: a program that breaks
//! one rule of the protocol makes the run exit 1 and name that rule, and a slow one makes it exit 3. Three more
//! tests run main() on real workloads (the interpreted run, release build and figure check): the threshold exit,
//! the invalid-run exit and files, and the figure check. A smoke run of every row holds the three programs of each to the same
//! checksums (Node only where it is installed). Others pin where main() writes (`--work` is required, the `file_io`
//! workload writes under it, and the scorecard's file name is refused outside `--verdict`), what it takes for a machine that can
//! measure (AC power, an id), and a `--cargo-prefix` word with spaces in it.
//!
//! Interpreted from the repository checkout; it uses packages from windjammer-ecosystem (`WJ_ECOSYSTEM`, or checked out at the
//! repository root). Without it the tests skip and say so,
//! or fail when `WJ_REQUIRE_TOOLCHAINS` is set (the repo's convention for missing prerequisites).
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

fn ecosystem() -> Option<PathBuf> {
    let dir = match std::env::var("WJ_ECOSYSTEM") {
        Ok(d) if !d.is_empty() => PathBuf::from(d),
        _ => root().join("windjammer-ecosystem"),
    };
    if dir.join("packages").is_dir() {
        return Some(dir);
    }
    let require = std::env::var("WJ_REQUIRE_TOOLCHAINS")
        .map(|v| !v.is_empty() && v != "0")
        .unwrap_or(false);
    assert!(
        !require,
        "windjammer-ecosystem is not available (set WJ_ECOSYSTEM) and WJ_REQUIRE_TOOLCHAINS is set"
    );
    eprintln!("SKIPPED: windjammer-ecosystem is not available (set WJ_ECOSYSTEM)");
    None
}

/// Runs the script with the grants its header lists; returns (exit code, stdout + stderr).
fn run_script(eco: &Path, work: &Path, args: &[&str]) -> (i32, String) {
    run_script_with(eco, work, &[], args)
}

/// `run_script` with more grants, and with the stand-in programs of `<work>/stubs` (see `stub`) first on PATH.
fn run_script_with(eco: &Path, work: &Path, grants: &[&str], args: &[&str]) -> (i32, String) {
    let w = work.display().to_string();
    let mut cmd = Command::new(WJ);
    cmd.args(["run", "--interpret"]);
    for g in [
        format!("fs.read={}/**", eco.display()),
        format!("process={WJ}"),
        "process=node".to_string(),
        "process=cargo".to_string(),
        "process=git".to_string(),
        "process=uname".to_string(),
        "process=cat".to_string(),
        "process=find".to_string(),
        "process=ioreg".to_string(),
        "process=pmset".to_string(),
        format!("process={w}/bin/ivr_exe"),
        format!("process={w}/bin/ivr_wj"),
        format!("fs.write={w}/**"),
        format!("fs.read={w}/**"),
    ] {
        cmd.args(["--allow", &g]);
    }
    for g in grants {
        cmd.args(["--allow", g]);
    }
    let path = std::env::var("PATH").unwrap_or_default();
    let out = cmd
        .env("PATH", format!("{w}/stubs:{path}"))
        .arg("scripts/wj/interp_vs_rust.wj")
        .arg("--")
        .args(args)
        .env("WJ_ECOSYSTEM", eco)
        // the generated project builds in its own target under the work dir, not in this test's cargo target
        .env_remove("CARGO_TARGET_DIR")
        .current_dir(root())
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    (out.status.code().unwrap_or(-1), text)
}

/// Puts a shell script named `name` into `<work>/stubs`, which `run_script_with` has first on PATH.
fn stub(work: &Path, name: &str, body: &str) {
    let path = work.join("stubs").join(name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn selftest_and_replay_exit_codes() {
    let Some(eco) = ecosystem() else { return };
    let scratch = Scratch::new("interp-vs-rust-selftest");
    let work = scratch.path().display().to_string();
    let (code, text) = run_script(
        &eco,
        scratch.path(),
        &["--selftest", "--wj", WJ, "--work", &work],
    );
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("interp_vs_rust selftest: ok"), "{text}");
    assert!(
        text.contains("through the real --replay process"),
        "the replay subprocess stage did not run:\n{text}"
    );
}

/// main() on the real sort_vec workload: a smoke run is far below the 80% library ladder (interpreted against a release
/// build), so --check-ladder must exit 3 (LADDER_EXIT), after the file is written.
#[test]
fn main_exits_3_when_the_ladder_is_missed() {
    let Some(eco) = ecosystem() else { return };
    let scratch = Scratch::new("interp-vs-rust-main-ladder");
    let work = scratch.path().display().to_string();
    let (code, text) = run_script(
        &eco,
        scratch.path(),
        &[
            "--wj",
            WJ,
            "--smoke",
            "--no-node",
            "--only",
            "sort_vec",
            "--check-ladder",
            "--work",
            &work,
        ],
    );
    assert_eq!(code, 3, "{text}");
    assert!(text.contains("LADDER NOT MET"), "{text}");
    assert!(
        scratch.path().join("interp-vs-rust.smoke.json").is_file(),
        "the smoke file was not written:\n{text}"
    );
}

/// A partial (--only, one process) measurement is not a result: exit 1, `<name>.invalid.json` written, the results path never.
#[test]
fn main_invalid_run_writes_only_the_invalid_file_and_exits_1() {
    let Some(eco) = ecosystem() else { return };
    let scratch = Scratch::new("interp-vs-rust-main-invalid");
    let work = scratch.path().display().to_string();
    let out = format!("{work}/r.json");
    let (code, text) = run_script(
        &eco,
        scratch.path(),
        &[
            "--wj",
            WJ,
            "--no-node",
            "--only",
            "loop5m",
            "--processes",
            "1",
            "--out",
            &out,
            "--work",
            &work,
        ],
    );
    assert_eq!(code, 1, "{text}");
    let invalid = scratch.path().join("r.invalid.json");
    assert!(invalid.is_file(), "r.invalid.json was not written:\n{text}");
    assert!(
        !scratch.path().join("r.json").exists(),
        "an invalid run wrote the results path:\n{text}"
    );
    let doc: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(invalid).unwrap()).unwrap();
    assert_eq!(doc["valid"], serde_json::Value::Bool(false), "{doc}");
    // the producer release_scorecard.wj registers for interp-vs-rust.json (VS_RUST_HARNESS); without it no result is read
    assert_eq!(doc["producer"], "scripts/wj/interp_vs_rust.wj", "{doc}");
    // the file names the machine by its label or the start of a hash, never by the name the machine has
    let machine = doc["machine"].as_str().unwrap();
    let id = doc["machine_id"].as_str().unwrap();
    assert!(
        id.is_empty() && machine.is_empty()
            || id.len() == 64
                && (machine == format!("unlisted-{}", &id[..12]) || !machine.is_empty()),
        "{doc}"
    );
    if let Ok(o) = Command::new("hostname").output() {
        assert_ne!(machine, String::from_utf8_lossy(&o.stdout).trim(), "{doc}");
    }
}

/// A run on battery is not a measurement, nor is one on a machine whose id cannot be read: exit 1, only the invalid file, and both
/// reasons named. The programs that tell are stand-ins, so the test does not depend on the machine's own power.
#[test]
fn main_on_battery_without_an_id_is_invalid() {
    let Some(eco) = ecosystem() else { return };
    let scratch = Scratch::new("interp-vs-rust-main-battery");
    let supply = "/sys/class/power_supply";
    stub(
        scratch.path(),
        "find",
        &format!("printf '{supply}/BAT0/type:Battery\\n{supply}/AC/type:Mains\\n{supply}/AC/online:0\\n'"),
    );
    stub(
        scratch.path(),
        "pmset",
        "echo \"Now drawing from 'Battery Power'\"",
    );
    stub(
        scratch.path(),
        "cat",
        "echo 'cat: planted failure' >&2; exit 1",
    );
    stub(
        scratch.path(),
        "ioreg",
        "echo 'ioreg: planted failure' >&2; exit 1",
    );
    let work = scratch.path().display().to_string();
    let out = format!("{work}/r.json");
    let args = [
        "--wj",
        WJ,
        "--no-node",
        "--only",
        "hashmap",
        "--processes",
        "1",
        "--out",
        &out,
        "--work",
        &work,
    ];
    let (code, text) = run_script(&eco, scratch.path(), &args);
    assert_eq!(code, 1, "{text}");
    assert!(!scratch.path().join("r.json").exists(), "{text}");
    let doc: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(scratch.path().join("r.invalid.json")).unwrap(),
    )
    .unwrap();
    let reasons = doc["invalid_reasons"].to_string();
    for want in [
        "not on AC power at the start",
        "not on AC power at the end",
        "the machine has no id",
    ] {
        assert!(
            reasons.contains(want),
            "\"{want}\" is not a reason: {reasons}\n{text}"
        );
    }
    assert_eq!(doc["power_start"], "battery", "{doc}");
    assert_eq!(doc["machine"], "", "{doc}");
}

/// --machine-id prints a line for BENCH_MACHINES that holds a hash, not the system's own id. The stand-ins answer as macOS does.
#[test]
fn machine_id_prints_a_hash_of_the_systems_id() {
    let Some(eco) = ecosystem() else { return };
    let scratch = Scratch::new("interp-vs-rust-machine-id");
    stub(scratch.path(), "uname", "echo Darwin");
    stub(
        scratch.path(),
        "ioreg",
        "echo '      \"IOPlatformSerialNumber\" = \"PLANTED\"'; echo '      \"IOPlatformUUID\" = \"12345678-90AB-CDEF-1234-567890ABCDEF\"'",
    );
    let (code, text) = run_script(&eco, scratch.path(), &["--machine-id"]);
    assert_eq!(code, 0, "{text}");
    assert_eq!(
        text.trim(),
        "Machine { label: \"macos-1\", os: \"macos\", id: \"06c479ad954ad531eb81dcdb0a479aed40b7e863c1dd76edc3a287a3ff8c6872\" },"
    );
}

/// Only --verdict writes the file the scorecard reads. Every other mode refuses its name before it builds or measures anything.
#[test]
fn the_scorecards_file_is_refused_outside_verdict_mode() {
    let Some(eco) = ecosystem() else { return };
    let scratch = Scratch::new("interp-vs-rust-main-official");
    let work = scratch.path().display().to_string();
    let out = format!("{work}/results/interp-vs-rust.json");
    let modes: [&[&str]; 3] = [&["--smoke"], &["--fixture", "met"], &["--only", "hashmap"]];
    for mode in modes {
        let mut args = vec!["--wj", WJ, "--no-node", "--out", &out, "--work", &work];
        args.extend(mode);
        let (code, text) = run_script(&eco, scratch.path(), &args);
        assert_eq!(code, 1, "{mode:?}: {text}");
        assert!(text.contains("is the scorecard's file"), "{mode:?}: {text}");
        assert!(
            !scratch.path().join("results").exists() && !scratch.path().join("gen").exists(),
            "{mode:?} wrote something:\n{text}"
        );
    }
}

/// --cargo-prefix given more than once: each value is one word, so a build gate gets an argument with spaces in one piece.
#[test]
fn cargo_prefix_given_twice_keeps_the_spaces_in_a_word() {
    let Some(eco) = ecosystem() else { return };
    let scratch = Scratch::new("interp-vs-rust-main-prefix");
    let log = scratch.path().join("gate.log");
    let work = scratch.path().display().to_string();
    // the gate notes its first argument, then runs the command after `--` in a target dir of its own
    stub(
        scratch.path(),
        "gate",
        &format!(
            "echo \"$1\" >> '{}'; shift 2; CARGO_TARGET_DIR='{work}/target' exec \"$@\"",
            log.display()
        ),
    );
    let gate = format!("{work}/stubs/gate");
    let (code, text) = run_script_with(
        &eco,
        scratch.path(),
        &[&format!("process={gate}")],
        &[
            "--wj",
            WJ,
            "--smoke",
            "--no-node",
            "--only",
            "strings",
            "--cargo-prefix",
            &gate,
            "--cargo-prefix",
            "key with spaces",
            "--cargo-prefix",
            "--",
            "--work",
            &work,
        ],
    );
    assert_eq!(code, 0, "{text}");
    assert_eq!(
        std::fs::read_to_string(&log).unwrap(),
        "key with spaces\nkey with spaces\n",
        "one line per cargo build:\n{text}"
    );
}

/// Runs one planted row (`--fixture`) through main(). A busy machine can stretch any program's sleeps past the steady limit, so
/// a run that calls a program other than `planted` "not steady" is taken again, up to ten times, in the same work dir so that
/// nothing is built twice.
fn run_fixture(eco: &Path, name: &str, planted: &str) -> (i32, String) {
    let mut last = (0, String::new());
    let scratch = Scratch::new(&format!("interp-vs-rust-fixture-{name}"));
    let work = scratch.path().display().to_string();
    for _ in 0..10 {
        last = run_script(
            eco,
            scratch.path(),
            &[
                "--wj",
                WJ,
                "--no-node",
                "--fixture",
                name,
                "--check-ladder",
                "--work",
                &work,
            ],
        );
        let busy = last
            .1
            .lines()
            .any(|l| l.contains("REFUSED not steady") && !l.contains(planted));
        if !busy {
            break;
        }
    }
    last
}

/// The control: steady programs, equal checksums, 60% of compiled speed. Without it the refusals below would prove nothing.
#[test]
fn fixture_met_exits_0() {
    let Some(eco) = ecosystem() else { return };
    let (code, text) = run_fixture(&eco, "met", "(none)");
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("ladder: met"), "{text}");
    assert!(!text.contains("REFUSED"), "{text}");
}

#[test]
fn fixture_below_target_exits_3() {
    let Some(eco) = ecosystem() else { return };
    let (code, text) = run_fixture(&eco, "below_target", "(none)");
    assert_eq!(code, 3, "{text}");
    assert!(text.contains("LADDER NOT MET: compute"), "{text}");
}

/// A planted row that breaks the protocol: exit 1 (never 3, the ladder is not looked at) and the broken rule named.
fn assert_refused(name: &str, planted: &str, rule: &str) {
    let Some(eco) = ecosystem() else { return };
    let (code, text) = run_fixture(&eco, name, planted);
    assert_eq!(code, 1, "{text}");
    assert!(
        text.lines()
            .any(|l| l.contains(&format!("{name}: REFUSED {rule}"))),
        "the run did not name \"{rule}\":\n{text}"
    );
    assert!(!text.contains("LADDER NOT MET"), "{text}");
}

#[test]
fn fixture_short_input_is_refused() {
    assert_refused("short_input", "Rust twin", "input too small: Rust twin");
}

#[test]
fn fixture_drift_is_refused() {
    assert_refused("drift", "interpreted", "not steady: interpreted");
}

#[test]
fn fixture_cached_result_is_refused() {
    assert_refused(
        "cached_result",
        "(none)",
        "checksum chain broken: Rust twin",
    );
}

#[test]
fn fixture_ignored_seed_is_refused() {
    assert_refused("ignored_seed", "(none)", "checksum mismatch: interpreted");
}

/// `wj build` is given another program than the interpreter: what a compiler that changes a result looks like.
#[test]
fn fixture_compiled_differs_is_refused() {
    assert_refused(
        "compiled_differs",
        "(none)",
        "checksum mismatch: compiled Windjammer",
    );
}

/// Every row on its small input: the program interpreted, compiled by `wj build` and its twins print the same chained checksums.
#[test]
fn every_row_agrees_with_its_twins() {
    let Some(eco) = ecosystem() else { return };
    let scratch = Scratch::new("interp-vs-rust-all-rows");
    let work = scratch.path().display().to_string();
    let mut args = vec!["--wj", WJ, "--smoke", "--work", &work];
    let node = Command::new("node").arg("--version").output();
    if !node.is_ok_and(|o| o.status.success()) {
        eprintln!("node is not installed: the Node twins are not checked");
        args.push("--no-node");
    }
    let (code, text) = run_script(&eco, scratch.path(), &args);
    assert_eq!(code, 0, "{text}");
    let doc: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(scratch.path().join("interp-vs-rust.smoke.json")).unwrap(),
    )
    .unwrap();
    let rows = doc["workloads"].as_object().unwrap();
    for (name, row) in rows {
        assert!(
            row["compiled_wj"]["steady_s"].as_f64().unwrap_or(0.0) > 0.0
                && row["interp_pct_of_compiled_wj"].as_f64().unwrap_or(0.0) > 0.0,
            "{name} has no compiled Windjammer figure: {row}"
        );
    }
    let mut programs: Vec<String> = std::fs::read_dir(root().join("bench/interp/steady"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "wj"))
        .map(|p| p.file_stem().unwrap().to_string_lossy().into_owned())
        .collect();
    programs.sort();
    let mut measured: Vec<String> = rows.keys().cloned().collect();
    measured.sort();
    assert_eq!(
        measured, programs,
        "every program under bench/interp/steady is a row"
    );
}

/// main()'s figure check: a planted wrong written figure (--plant-figure-error halves values.library_pct_of_rust) makes the run
/// invalid and exit 1 with the check's message.
#[test]
fn main_figure_check_failure_exits_1() {
    let Some(eco) = ecosystem() else { return };
    let scratch = Scratch::new("interp-vs-rust-main-figure");
    let work = scratch.path().display().to_string();
    let (code, text) = run_script(
        &eco,
        scratch.path(),
        &[
            "--wj",
            WJ,
            "--smoke",
            "--no-node",
            "--only",
            "sort_vec",
            "--plant-figure-error",
            "--work",
            &work,
        ],
    );
    assert_eq!(code, 1, "{text}");
    assert!(text.contains("figure check FAILED"), "{text}");
}

/// Without --work main() stops before it runs anything: there is no shared default directory.
#[test]
fn main_without_work_exits_1() {
    let Some(eco) = ecosystem() else { return };
    let scratch = Scratch::new("interp-vs-rust-main-no-work");
    let (code, text) = run_script(
        &eco,
        scratch.path(),
        &["--wj", WJ, "--smoke", "--no-node", "--only", "sort_vec"],
    );
    assert_eq!(code, 1, "{text}");
    assert!(text.contains("--work DIR is required"), "{text}");
}

/// The file_io workload writes under --work, not in the shared OS temp dir. The workload removes its file at the end, so a
/// file planted under that name in the work dir is gone after the run only if the workload used the work dir.
#[test]
fn file_io_workload_writes_under_the_work_dir() {
    let Some(eco) = ecosystem() else { return };
    let scratch = Scratch::new("interp-vs-rust-main-file-io");
    let work = scratch.path().display().to_string();
    let planted = scratch.path().join("wj_ivr_file_io.txt");
    std::fs::write(&planted, "planted\n").unwrap();
    let (code, text) = run_script(
        &eco,
        scratch.path(),
        &[
            "--wj",
            WJ,
            "--smoke",
            "--no-node",
            "--only",
            "file_io",
            "--work",
            &work,
        ],
    );
    assert_eq!(code, 0, "{text}");
    assert!(
        !planted.exists(),
        "file_io did not write under the work dir:\n{text}"
    );
}
