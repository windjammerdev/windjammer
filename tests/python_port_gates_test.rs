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

//! Repository scripts that were ported from Python/shell to interpreted Windjammer (`scripts/wj/*.wj`) stay
//! pinned to their originals: `scripts/wj/port_gates.wj` runs every case under `tests/py_ports/` and requires the
//! port's stdout, stderr, exit code and output files to equal what the original produced (recorded in the case).
//!
//! The ports use packages from windjammer-ecosystem (`WJ_ECOSYSTEM`, or checked out or symlinked at the repository root as
//! `windjammer-ecosystem/`). Without it the tests skip and say so, or fail when `WJ_REQUIRE_TOOLCHAINS` is set.

#[path = "common/rel_key.rs"]
mod rel_key;
use rel_key::rel_key;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const WJ: &str = env!("CARGO_BIN_EXE_wj");

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn ecosystem_present() -> bool {
    let dir = match std::env::var("WJ_ECOSYSTEM") {
        Ok(d) if !d.is_empty() => PathBuf::from(d),
        _ => root().join("windjammer-ecosystem"),
    };
    if dir.join("packages").is_dir() {
        return true;
    }
    let require = std::env::var("WJ_REQUIRE_TOOLCHAINS").is_ok_and(|v| !v.is_empty() && v != "0");
    assert!(
        !require,
        "windjammer-ecosystem is not available (set WJ_ECOSYSTEM) and WJ_REQUIRE_TOOLCHAINS is set"
    );
    eprintln!("SKIPPED: windjammer-ecosystem is not available (set WJ_ECOSYSTEM)");
    false
}

fn gate(cases: &Path, extra: &[&str]) -> Output {
    gate_with_env(cases, extra, &[])
}

fn gate_with_env(cases: &Path, extra: &[&str], env: &[(&str, String)]) -> Output {
    Command::new(WJ)
        .args(["run", "scripts/wj/port_gates.wj", "--wj", WJ, "--cases"])
        .arg(cases)
        .args(extra)
        .current_dir(root())
        .envs(env.iter().map(|(k, v)| (k, v)))
        .output()
        .unwrap()
}

#[test]
fn every_port_matches_its_recorded_original() {
    if !ecosystem_present() {
        return;
    }
    let out = gate(&root().join("tests/py_ports"), &[]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "port gates failed:\n{stdout}\n{}", String::from_utf8_lossy(&out.stderr));
    assert!(stdout.contains("port gate cases passed"), "{stdout}");
}

/// A gate that cannot fail proves nothing: damage one recorded expectation and the gate must say FAIL.
#[test]
fn a_damaged_expectation_fails_the_gate() {
    if !ecosystem_present() {
        return;
    }
    let tmp = tempfile::TempDir::new().unwrap();
    let src = root().join("tests/py_ports");
    fs::copy(src.join("ORIGIN"), tmp.path().join("ORIGIN")).unwrap();
    let case = tmp.path().join("check_versions/consistent");
    fs::create_dir_all(&case).unwrap();
    for f in ["cmd", "cmd.record", "expected.stdout", "expected.stderr", "expected.code"] {
        fs::copy(src.join("check_versions/consistent").join(f), case.join(f)).unwrap();
    }
    copy_dir(&src.join("check_versions/consistent/tree"), &case.join("tree"));
    let ok = gate(tmp.path(), &[]);
    assert!(ok.status.success(), "undamaged copy must pass:\n{}", String::from_utf8_lossy(&ok.stdout));
    let want = fs::read_to_string(case.join("expected.stdout")).unwrap();
    fs::write(case.join("expected.stdout"), want.replace("Workspace version", "Workspace  version")).unwrap();
    let bad = gate(tmp.path(), &[]);
    assert!(!bad.status.success(), "a damaged expectation must fail the gate");
    assert!(String::from_utf8_lossy(&bad.stdout).contains("FAIL check_versions/consistent"));
}

/// Timing-derived values must never reach a comparison: a run that prints `1.5e-05` (Rust prints small floats in
/// scientific notation) must normalize to `#` exactly like `0.25`. The shared `normalize` pattern of the
/// timing-printing cases covers every form a program can print for a float: signs, exponents, `inf` and `NaN`.
#[test]
fn number_masking_covers_every_number_form() {
    if !ecosystem_present() {
        return;
    }
    let tmp = tempfile::TempDir::new().unwrap();
    fs::copy(root().join("tests/py_ports/ORIGIN"), tmp.path().join("ORIGIN")).unwrap();
    let case = tmp.path().join("rust_parity_run/number-forms");
    fs::create_dir_all(&case).unwrap();
    let forms = ["0.25", "-0.25", "1.5e-05", "2.0E+10", "-3e5", "1e-7", "inf", "-inf", "NaN", "nan", "Infinity"];
    let lines: String = forms.iter().map(|f| format!("\"v\": {f},\\n")).collect();
    fs::write(case.join("cmd"), format!("printf '{lines}'\n")).unwrap();
    fs::write(case.join("cmd.record"), fs::read(case.join("cmd")).unwrap()).unwrap();
    fs::copy(root().join("tests/py_ports/rust_parity_run/two-kernels/normalize"), case.join("normalize")).unwrap();
    fs::write(case.join("expected.stdout"), "\"v\": #,\n".repeat(forms.len())).unwrap();
    fs::write(case.join("expected.stderr"), "").unwrap();
    fs::write(case.join("expected.code"), "0\n").unwrap();
    let out = gate(tmp.path(), &[]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "a number form escaped the mask:\n{stdout}");
}

/// The mask lives in each case's `normalize` file, applied to what the port printed. A `sed` digit mask inside a
/// `cmd` runs first and hides forms it does not know (`#e-05`), so no case may carry one.
#[test]
fn no_case_masks_numbers_inside_its_cmd() {
    let mut offenders = Vec::new();
    let mut stack = vec![root().join("tests/py_ports")];
    while let Some(dir) = stack.pop() {
        for e in fs::read_dir(&dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                stack.push(p);
            } else if matches!(p.file_name().and_then(|n| n.to_str()), Some("cmd" | "cmd.record")) {
                let text = fs::read_to_string(&p).unwrap();
                if text.contains("s/[0-9]") {
                    offenders.push(rel_key(p.strip_prefix(root()).unwrap()));
                }
            }
        }
    }
    assert!(offenders.is_empty(), "digit-masking sed inside cmd (use a `normalize` file): {offenders:?}");
}

/// Every way the machine's git setup can reach a case: the environment that plants it. Each plant puts a warning (or a
/// trace line) on git's stderr or hides the case's untracked file, as an unreadable `~/.config/git/ignore` did on a
/// sandboxed Mac. The excludes file's name is longer than any file system allows, so git warns whoever runs the test
/// (root reads a file whose mode is 000).
fn git_plants(m: &Path) -> Vec<(&'static str, Vec<(&'static str, String)>)> {
    let path = |p: &str| m.join(p).to_string_lossy().replace('\\', "/");
    let unreadable = path(&"n".repeat(300));
    let warns = format!("[core]\n\texcludesFile = {unreadable}\n");
    for dir in ["home", "xdg-config/git", "xdg-ignore/git", "empty"] {
        fs::create_dir_all(m.join(dir)).unwrap();
    }
    for file in [
        "system.gitconfig",
        "global.gitconfig",
        "home/.gitconfig",
        "xdg-config/git/config",
    ] {
        fs::write(m.join(file), &warns).unwrap();
    }
    fs::write(m.join("xdg-ignore/git/ignore"), "untracked.txt\n").unwrap();
    vec![
        (
            "the system config",
            vec![
                ("GIT_CONFIG_SYSTEM", path("system.gitconfig")),
                ("GIT_CONFIG_NOSYSTEM", "0".into()),
            ],
        ),
        (
            "GIT_CONFIG_GLOBAL",
            vec![("GIT_CONFIG_GLOBAL", path("global.gitconfig"))],
        ),
        (
            "~/.gitconfig",
            vec![("HOME", path("home")), ("XDG_CONFIG_HOME", path("empty"))],
        ),
        (
            "the XDG config",
            vec![
                ("HOME", path("empty")),
                ("XDG_CONFIG_HOME", path("xdg-config")),
            ],
        ),
        (
            "the XDG ignore file",
            vec![
                ("HOME", path("empty")),
                ("XDG_CONFIG_HOME", path("xdg-ignore")),
            ],
        ),
        (
            "config injected by GIT_CONFIG_COUNT",
            vec![
                ("GIT_CONFIG_COUNT", "1".into()),
                ("GIT_CONFIG_KEY_0", "core.excludesFile".into()),
                ("GIT_CONFIG_VALUE_0", unreadable.clone()),
            ],
        ),
        (
            "config injected by `git -c`",
            vec![(
                "GIT_CONFIG_PARAMETERS",
                format!("'core.excludesfile'='{unreadable}'"),
            )],
        ),
        ("GIT_TRACE", vec![("GIT_TRACE", "1".into())]),
        (
            "a calling repository's GIT_DIR",
            vec![("GIT_DIR", path("empty/no-such.git"))],
        ),
    ]
}

/// A case sees no git setup of the machine that runs the gate. Each plant of [`git_plants`] is first shown to change what
/// a plain git prints here (else it proves nothing), then the gate must still see the clean output, in `cmd` and in
/// `cmd.record`.
#[test]
fn cases_run_with_a_hermetic_git() {
    if !ecosystem_present() {
        return;
    }
    const STATUS: &str = "git init -q && git status --porcelain --untracked-files=all";
    let (cases, machine) = (
        tempfile::TempDir::new().unwrap(),
        tempfile::TempDir::new().unwrap(),
    );
    let case = write_case(
        cases.path(),
        "git_env/untracked-is-listed",
        &format!("{STATUS}; rc=$?; rm -rf .git; exit $rc\n"),
        &[("untracked.txt", "x\n")],
        "?? untracked.txt\n",
    );
    let recorded = [
        ("expected.stdout", "?? untracked.txt\n"),
        ("expected.stderr", ""),
        ("expected.code", "0\n"),
    ];

    let mut reached = Vec::new();
    for (plant, env) in git_plants(machine.path()) {
        let probe = tempfile::TempDir::new().unwrap();
        fs::write(probe.path().join("untracked.txt"), "x\n").unwrap();
        let mut plain = Command::new("sh");
        plain.args(["-c", STATUS]).current_dir(probe.path());
        for (k, _) in std::env::vars().filter(|(k, _)| k.starts_with("GIT_")) {
            plain.env_remove(k);
        }
        let shown = plain
            .envs(env.iter().map(|(k, v)| (k, v)))
            .output()
            .unwrap();
        assert!(
            shown.stdout != b"?? untracked.txt\n" || !shown.stderr.is_empty(),
            "{plant}: the plant does not change what a plain git prints, so it proves nothing"
        );
        let out = gate_with_env(cases.path(), &[], &env);
        if !out.status.success() {
            reached.push(format!(
                "{plant}:\n{}",
                String::from_utf8_lossy(&out.stdout)
            ));
        }
        let record = gate_with_env(cases.path(), &["--record"], &env);
        assert!(
            record.status.success(),
            "{plant}: {}",
            String::from_utf8_lossy(&record.stdout)
        );
        for (file, text) in recorded {
            let got = fs::read_to_string(case.join(file)).unwrap();
            if got != text {
                reached.push(format!("{plant}, --record: {file} is {got:?}"));
            }
            fs::write(case.join(file), text).unwrap();
        }
    }
    assert!(
        reached.is_empty(),
        "the machine's git setup reached a case:\n{}",
        reached.join("\n")
    );
}

/// The system config and attributes files have fixed places (`/etc`), where a test cannot plant one. A case that names a
/// system config of its own shows that they are off for it.
#[test]
fn cases_run_without_the_system_git_config() {
    if !ecosystem_present() {
        return;
    }
    let cases = tempfile::TempDir::new().unwrap();
    write_case(
        cases.path(),
        "git_env/system-is-off",
        "GIT_CONFIG_SYSTEM=$W/system git config --get machine.setting; echo \"exit=$? attributes=$GIT_ATTR_NOSYSTEM\"\n",
        &[("system", "[machine]\n\tsetting = reached\n")],
        "exit=1 attributes=1\n",
    );
    let out = gate(cases.path(), &[]);
    assert!(
        out.status.success(),
        "a system file reached a case:\n{}",
        String::from_utf8_lossy(&out.stdout)
    );
}

/// Write the case `name` (`<port>/<case>`) under `cases`: `cmd` for both the port and its original, the input files,
/// and a recorded clean exit that prints `stdout`. Returns the case directory.
fn write_case(cases: &Path, name: &str, cmd: &str, tree: &[(&str, &str)], stdout: &str) -> PathBuf {
    let case = cases.join(name);
    fs::create_dir_all(case.join("tree")).unwrap();
    fs::copy(root().join("tests/py_ports/ORIGIN"), cases.join("ORIGIN")).unwrap();
    for (file, text) in tree {
        fs::write(case.join("tree").join(file), text).unwrap();
    }
    let files = [
        ("cmd", cmd),
        ("cmd.record", cmd),
        ("expected.stdout", stdout),
        ("expected.stderr", ""),
        ("expected.code", "0\n"),
    ];
    for (file, text) in files {
        fs::write(case.join(file), text).unwrap();
    }
    case
}

fn copy_dir(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for e in fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let dest = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy_dir(&e.path(), &dest);
        } else {
            fs::copy(e.path(), dest).unwrap();
        }
    }
}
