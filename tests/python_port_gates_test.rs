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
    // a scratch directory whose path has a space, as a Windows profile's temp directory can
    let tmp = tempfile::TempDir::new().unwrap();
    let scratch = tmp.path().join("port gates");
    fs::create_dir(&scratch).unwrap();
    let env = [("TMPDIR", scratch.to_string_lossy().into_owned())];
    let out = gate_with_env(&root().join("tests/py_ports"), &[], &env);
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
        "GIT_CONFIG_SYSTEM=\"$W/system\" git config --get machine.setting; echo \"exit=$? attributes=$GIT_ATTR_NOSYSTEM\"\n",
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

/// A stand-in for wj that prints the file it is given, and its own arguments after that, one per line.
fn write_fake_wj(path: &Path) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(
        path,
        "#!/bin/sh\ncat \"$1\"; shift; printf '%s\\n' \"$@\"\n",
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }
}

/// The gate as another directory's user starts it: in `cwd`, with `wj` and `cases` spelled as given.
fn gate_in(cwd: &Path, wj: &str, cases: &str, env: &[(&str, &str)]) -> Output {
    Command::new(WJ)
        .arg("run")
        .arg(root().join("scripts/wj/port_gates.wj"))
        .args(["--wj", wj, "--cases", cases])
        .current_dir(cwd)
        .envs(env.iter().copied())
        .output()
        .unwrap()
}

/// Paths reach a case as the shell's arguments, never as text of its script: a space, a backslash and a `$` in the
/// scratch directory and in the path of wj stay what they are, in the command line and in the grants.
#[test]
fn a_case_keeps_a_path_with_a_space_a_backslash_and_a_dollar() {
    if !ecosystem_present() {
        return;
    }
    let tmp = tempfile::TempDir::new().unwrap();
    let odd = tmp.path().join("a b\\$HOME c");
    write_fake_wj(&odd.join("bin/wj"));
    write_case(
        &odd.join("cases"),
        "paths/odd",
        "\"$WJ\" \"$W/data.txt\" \"$TMPDIR\" \"$@\"\n",
        &[("data.txt", "found\n")],
        "found\n#\n--allow\nfs.read=$W/**\n--allow\nfs.write=$W/**\n",
    );
    fs::write(
        odd.join("cases/paths/odd/normalize"),
        "(?m)^[^$\\n]*a b.*HOME c$\n",
    )
    .unwrap();
    let at = |p: &Path| p.to_string_lossy().into_owned();
    let out = gate_in(
        &root(),
        &at(&odd.join("bin/wj")),
        &at(&odd.join("cases")),
        &[("TMPDIR", &at(&odd))],
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
}

/// A case runs in its scratch directory: `--wj` and `$TMPDIR` given relative to the directory the gate is started in still
/// name the same files there, and a relative path in the command line names a file of the case.
#[test]
fn relative_paths_are_resolved_before_a_case_runs() {
    if !ecosystem_present() {
        return;
    }
    let tmp = tempfile::TempDir::new().unwrap();
    write_fake_wj(&tmp.path().join("bin/wj"));
    write_case(
        &tmp.path().join("scratch/cases"),
        "paths/relative",
        "\"$WJ\" data.txt; cat \"$W/data.txt\" \"$TMPDIR/cases/paths/relative/tree/data.txt\"\n",
        &[("data.txt", "found\n")],
        "found\n\nfound\nfound\n",
    );
    let out = gate_in(
        tmp.path(),
        "bin/wj",
        "scratch/cases",
        &[("TMPDIR", "scratch")],
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    // a bare name is a program on $PATH, not a file here
    let path = std::env::var_os("PATH").unwrap();
    let path = std::env::join_paths(
        std::iter::once(tmp.path().join("bin")).chain(std::env::split_paths(&path)),
    )
    .unwrap();
    fs::copy(
        tmp.path().join("bin/wj"),
        tmp.path().join("bin/wj-stand-in"),
    )
    .unwrap();
    let env = [("TMPDIR", "scratch"), ("PATH", path.to_str().unwrap())];
    let out = gate_in(tmp.path(), "wj-stand-in", "scratch/cases", &env);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    // the same binary as Windows spells it
    let env = [("TMPDIR", "scratch"), ("OS", "Windows_NT")];
    let out = gate_in(tmp.path(), "bin\\wj", "scratch/cases", &env);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
}

/// A checkout with `core.autocrlf` gives every text file of a case CRLF line endings. The gate reads them as LF.
#[test]
fn a_case_checked_out_with_crlf_passes() {
    if !ecosystem_present() {
        return;
    }
    let cases = tempfile::TempDir::new().unwrap();
    let case = write_case(
        cases.path(),
        "crlf/fixture",
        "echo 'took 12 ms'\necho made > made.txt\necho warn >&2\n",
        &[],
        "took # ms\n",
    );
    fs::write(case.join("expected.stderr"), "warn\n").unwrap();
    fs::write(case.join("normalize"), "[0-9]+\nnever\n").unwrap();
    fs::create_dir(case.join("expected_tree")).unwrap();
    fs::write(case.join("expected_tree/made.txt"), "made\n").unwrap();
    assert!(
        gate(cases.path(), &[]).status.success(),
        "the case must pass before its files are converted"
    );
    for file in [
        "cmd",
        "expected.stdout",
        "expected.stderr",
        "expected.code",
        "normalize",
        "expected_tree/made.txt",
    ] {
        let text = fs::read_to_string(case.join(file)).unwrap();
        fs::write(case.join(file), text.replace('\n', "\r\n")).unwrap();
    }
    let origin = fs::read_to_string(cases.path().join("ORIGIN")).unwrap();
    fs::write(cases.path().join("ORIGIN"), origin.replace('\n', "\r\n")).unwrap();
    let out = gate(cases.path(), &[]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
}

/// On Windows a run's CRLF is the platform's and is read as LF, in what it prints and in the files it writes. Elsewhere a
/// port that writes CRLF differs from its original, and the gate says so.
#[test]
fn a_run_that_writes_crlf_passes_on_windows_only() {
    if !ecosystem_present() {
        return;
    }
    let cases = tempfile::TempDir::new().unwrap();
    let cmd = "printf 'one\\r\\ntwo\\r\\n'; printf 'made\\r\\n' > made.txt\n";
    let case = write_case(cases.path(), "crlf/output", cmd, &[], "one\ntwo\n");
    fs::create_dir(case.join("expected_tree")).unwrap();
    fs::write(case.join("expected_tree/made.txt"), "made\n").unwrap();
    let windows = gate_with_env(cases.path(), &[], &[("OS", "Windows_NT".into())]);
    assert!(
        windows.status.success(),
        "{}",
        String::from_utf8_lossy(&windows.stdout)
    );
    if cfg!(windows) {
        return;
    }
    let out = gate(cases.path(), &[]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        !out.status.success(),
        "CRLF output must fail here:\n{stdout}"
    );
    for problem in [
        "stdout differs: the run's line endings are CRLF",
        "file made.txt differs: the run's line endings are CRLF",
    ] {
        assert!(stdout.contains(problem), "{stdout}");
    }
}

/// Recorded cases hold exact bytes, scripts with a `#!` line among them, so git must not convert one on checkout: with
/// `core.autocrlf` on, every file still comes out as committed.
#[test]
fn a_checkout_never_converts_a_case_file() {
    let tmp = tempfile::TempDir::new().unwrap();
    let git = |line: &str| {
        let out = Command::new("sh")
            .args([
                "-c",
                line,
                "git",
                &tmp.path().to_string_lossy().replace('\\', "/"),
            ])
            .current_dir(root())
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{line}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    };
    let listed = git("git ls-files -z -- tests/py_ports");
    let files: Vec<&str> = listed.split('\0').filter(|f| !f.is_empty()).collect();
    assert!(
        files.len() > 300,
        "only {} case files are tracked",
        files.len()
    );
    for (dir, convert) in [("as-committed", false), ("converted", true)] {
        git(&format!(
            "git ls-files -z -- tests/py_ports | git -c core.autocrlf={convert} checkout-index --stdin -z --prefix=\"$1/{dir}/\""
        ));
    }
    let bytes = |dir: &str, file: &str| fs::read(tmp.path().join(dir).join(file)).unwrap();
    let changed: Vec<&str> = files
        .into_iter()
        .filter(|f| bytes("as-committed", f) != bytes("converted", f))
        .collect();
    assert!(
        changed.is_empty(),
        "{} case files change on checkout: {changed:?}",
        changed.len()
    );
}

/// The variables of a command line that hold a path (or, for `$@`, a list with paths) and may contain spaces.
const PATH_VARIABLES: [&str; 8] = ["W", "WJ", "REPO", "SCRIPTS", "ORIG", "TMPDIR", "D0", "@"];

/// The uses of a [`PATH_VARIABLES`] variable in shell text `cmd` that the shell would split at a space (outside quotes) or
/// not expand at all (in single quotes), and every use of the retired `$ALLOW`.
fn unquoted_paths(cmd: &str) -> Vec<String> {
    let chars: Vec<char> = cmd.chars().collect();
    let (mut found, mut quote, mut i) = (Vec::new(), None, 0);
    while i < chars.len() {
        let c = chars[i];
        i += 1;
        match (c, quote) {
            ('\\', None | Some('"')) => i += 1,
            ('"' | '\'', None) => quote = Some(c),
            (_, Some(q)) if c == q => quote = None,
            ('$', _) => {
                let braced = chars.get(i) == Some(&'{');
                let rest = &chars[i + usize::from(braced)..];
                let word = rest
                    .iter()
                    .take_while(|c| c.is_ascii_alphanumeric() || **c == '_')
                    .count();
                let name: String = rest[..if rest.first() == Some(&'@') { 1 } else { word }]
                    .iter()
                    .collect();
                if name == "ALLOW"
                    || (quote != Some('"') && PATH_VARIABLES.contains(&name.as_str()))
                {
                    found.push(format!("${name}"));
                }
            }
            _ => {}
        }
    }
    found
}

/// No case may break on a scratch directory, repository or wj whose path has a space.
#[test]
fn every_path_in_a_cmd_is_quoted() {
    let (mut seen, mut offenders) = (0, Vec::new());
    for port in fs::read_dir(root().join("tests/py_ports"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.is_dir())
    {
        for case in fs::read_dir(port).unwrap().map(|e| e.unwrap().path()) {
            for file in ["cmd", "cmd.record"] {
                let path = case.join(file);
                let bad = unquoted_paths(&fs::read_to_string(&path).unwrap());
                seen += 1;
                if !bad.is_empty() {
                    offenders.push(format!(
                        "{}: {}",
                        rel_key(path.strip_prefix(root()).unwrap()),
                        bad.join(" ")
                    ));
                }
            }
        }
    }
    assert!(seen >= 126, "only {seen} command lines were read");
    offenders.sort();
    assert!(
        offenders.is_empty(),
        "write these in double quotes:\n{}",
        offenders.join("\n")
    );
}

/// Must-fail for the scan above.
#[test]
fn the_quoting_scan_flags_an_unquoted_path() {
    for (cmd, want) in [
        ("$WJ run \"$@\" \"$SCRIPTS/x.wj\"", "$WJ"),
        ("\"$WJ\" run $@ \"$SCRIPTS/x.wj\"", "$@"),
        ("\"$WJ\" run \"$@\" $SCRIPTS/x.wj", "$SCRIPTS"),
        ("\"$WJ\" run $ALLOW \"$SCRIPTS/x.wj\"", "$ALLOW"),
        ("\"$WJ\" run \"$ALLOW\" x.wj", "$ALLOW"),
        ("cp a ${TMPDIR:-/tmp}/b", "$TMPDIR"),
        ("cat \"a\"$W/b", "$W"),
        ("cat 'x'\"y\" $REPO/b", "$REPO"),
        ("echo '$W'", "$W"),
        ("echo \\\"$W\\\"", "$W"),
    ] {
        assert_eq!(unquoted_paths(cmd), [want], "{cmd}");
    }
    for cmd in [
        "PATH=\"$W/bin:$PATH\" \"$WJ\" run \"$@\" \"$SCRIPTS/x.wj\"; rc=$?; exit $rc",
        "cat \"it's $W\"; echo '\"' \"$REPO\"",
        "echo \\$W \"\\$W\" $WIDTH ${WJ_CAPS}",
    ] {
        assert!(
            unquoted_paths(cmd).is_empty(),
            "{cmd}: {:?}",
            unquoted_paths(cmd)
        );
    }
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
