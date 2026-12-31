//! The parts of the command layer that hold a decision and are called by several commands: compiled verdicts, the scratch
//! janitor, the diagnostics splitter, agent-mode output, watch mode, and the commands that delete files by age. Each
//! test states one rule and one near miss of it.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime};
use tempfile::TempDir;
use windjammer::cli::{
    agent_wrap, eval, stdin_diagnostics, stdin_text, tmp_janitor, verdict, watch,
};
use windjammer::diagnostics::{Diagnostic, Span};

const HOUR: Duration = Duration::from_secs(3600);

fn args(line: &str) -> Vec<String> {
    line.split_whitespace().map(String::from).collect()
}

fn write(root: &Path, rel: &str, text: &str) -> PathBuf {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(&p, text).unwrap();
    p
}

// --- compiled verdicts ---------------------------------------------------------------------------------------------

#[test]
fn a_verdict_is_read_only_under_its_own_key_and_format() {
    let d = TempDir::new().unwrap();
    let key = |text: &str| verdict::key(&[("main.wj".into(), text.into())], "c");
    let (mine, other) = (key("a"), key("b"));
    verdict::store_in(
        d.path(),
        &verdict::Verdict::new(&mine, verdict::Outcome::Accepted, false),
        8,
    );
    let entry = |k: &str| d.path().join(format!("{k}.json"));
    let stored = std::fs::read_to_string(entry(&mine)).unwrap();
    // the entry of one program under the name of another
    std::fs::write(entry(&other), &stored).unwrap();
    assert_eq!(verdict::load_from(d.path(), &other), None);
    // an entry of another format under its own name
    assert!(stored.contains("\"format\":1"), "{stored}");
    std::fs::write(
        entry(&mine),
        stored.replace("\"format\":1", "\"format\":99"),
    )
    .unwrap();
    assert_eq!(verdict::load_from(d.path(), &mine), None);
}

#[test]
fn the_verdict_of_a_cargo_build_is_recorded_for_its_program() {
    let d = TempDir::new().unwrap();
    let unique = d.path().display().to_string();
    let program = write(
        d.path(),
        "main.wj",
        &format!("// {unique}\nfn main() {{\n}}\n"),
    );
    assert_eq!(verdict::lookup(&program), None);
    verdict::record_cargo_json(&program, true, "", true);
    let found = verdict::lookup(&program).expect("the build was recorded");
    assert_eq!(
        (found.outcome, found.release),
        (verdict::Outcome::Accepted, true)
    );
}

#[test]
fn a_verdict_names_the_code_the_message_and_the_place() {
    let span = Span {
        file: "src/deep/main.wj".into(),
        byte_start: 0,
        byte_end: 1,
        line_start: 7,
        col_start: 1,
        line_end: 7,
        col_end: 2,
        label: None,
    };
    assert_eq!(
        verdict::summary(&Diagnostic::error("WJ0003", "type mismatch").at(span)),
        "WJ0003 type mismatch at main.wj:7"
    );
    assert_eq!(
        verdict::summary(&Diagnostic::error("WJ0003", "type mismatch")),
        "WJ0003 type mismatch"
    );
}

// --- scratch janitor and `wj clean` --------------------------------------------------------------------------------

#[test]
fn only_a_segment_that_could_be_a_process_id_is_one() {
    assert_eq!(
        tmp_janitor::pid_candidates("wj-7-123456789-1234-12a"),
        vec![1234]
    );
}

#[test]
fn a_scratch_directory_exactly_at_the_threshold_stays() {
    let free = |_: u32| false;
    assert!(!tmp_janitor::is_candidate(
        "wj-x",
        6 * HOUR,
        6 * HOUR,
        &free
    ));
    assert!(tmp_janitor::is_candidate(
        "wj-x",
        6 * HOUR + Duration::from_nanos(1),
        6 * HOUR,
        &free
    ));
}

/// `wj ARGS` with its own temp dir, home and working directory; stdout and stderr.
#[cfg(unix)]
fn wj_in(d: &TempDir, line: &str) -> String {
    let (tmp, home, cwd) = (
        d.path().join("tmp"),
        d.path().join("home"),
        d.path().join("cwd"),
    );
    for p in [&tmp, &home, &cwd] {
        std::fs::create_dir_all(p).unwrap();
    }
    let o = Command::new(env!("CARGO_BIN_EXE_wj"))
        .args(args(line))
        .current_dir(cwd)
        .env("TMPDIR", tmp)
        .env("HOME", home)
        .env_remove("WJ_CACHE_DIR")
        .env_remove("CARGO_TARGET_DIR")
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    );
    assert!(o.status.success(), "{text}");
    text
}

/// A directory `tmp/NAME` of `d` holding `bytes` bytes, last changed `age` ago.
#[cfg(unix)]
fn aged(d: &TempDir, name: &str, bytes: usize, age: Duration) -> PathBuf {
    let dir = d.path().join("tmp").join(name);
    write(&dir, "f", &"x".repeat(bytes));
    std::fs::File::open(&dir)
        .unwrap()
        .set_modified(SystemTime::now() - age)
        .unwrap();
    dir
}

#[cfg(unix)]
#[test]
fn clean_tmp_counts_hours_and_reports_what_it_removed() {
    let d = TempDir::new().unwrap();
    let (old_a, old_b) = (
        aged(&d, "wj-old-a", 100, 3 * HOUR),
        aged(&d, "wj-old-b", 100, 3 * HOUR),
    );
    let recent = aged(&d, "wj-recent", 100, HOUR * 3 / 2);
    let plan = wj_in(&d, "clean --tmp --older-than-hours 2");
    assert!(
        plan.contains("2 stale wj-* dir(s), 200 B; dry run"),
        "{plan}"
    );
    assert!(old_a.exists() && old_b.exists());
    let done = wj_in(&d, "clean --tmp --older-than-hours 2 --yes");
    assert!(done.contains("removed 2 dir(s), 200 B"), "{done}");
    assert!(!old_a.exists() && !old_b.exists());
    assert!(recent.exists(), "an hour and a half is less than 2 hours");
}

#[cfg(unix)]
#[test]
fn clean_removes_stale_compiler_directories_from_the_temp_dir_and_nothing_else() {
    let d = TempDir::new().unwrap();
    let gone = [
        aged(&d, "windjammer-test", 1024, 3 * HOUR),
        aged(&d, "wj_old", 2048, 3 * HOUR),
        aged(&d, "windjammer-old", 4096, 3 * HOUR),
    ];
    let kept = [
        aged(&d, "wj_new", 10, HOUR * 3 / 2),
        aged(&d, "someone-else", 10, 3 * HOUR),
    ];
    let file = write(&d.path().join("tmp"), "wj_file", "x");
    std::fs::File::options()
        .write(true)
        .open(&file)
        .unwrap()
        .set_modified(SystemTime::now() - 3 * HOUR)
        .unwrap();
    let out = wj_in(&d, "clean");
    assert!(gone.iter().all(|p| !p.exists()), "{out}");
    assert!(kept.iter().all(|p| p.exists()) && file.exists(), "{out}");
    assert!(out.contains("Freed approximately 7.0 KB"), "{out}");
    // a second run, now with a test directory in use
    let in_use = aged(&d, "windjammer-test", 10, HOUR * 3 / 2);
    let out = wj_in(&d, "clean");
    assert!(in_use.exists() && out.contains("Nothing to clean"), "{out}");
}

#[cfg(unix)]
#[test]
fn clean_all_leaves_an_empty_nested_target_directory() {
    let d = TempDir::new().unwrap();
    let nested = |name: &str| d.path().join("cwd").join(name).join("target");
    std::fs::create_dir_all(nested("empty").join("release")).unwrap();
    write(&nested("full"), "release/f", "x");
    let out = wj_in(&d, "clean --all");
    assert!(
        nested("empty").exists() && !nested("full").exists(),
        "{out}"
    );
}

#[cfg(unix)]
#[test]
fn clean_generated_says_how_much_each_directory_holds() {
    let d = TempDir::new().unwrap();
    write(&d.path().join("cwd"), "gen/a.rs", &"x".repeat(2048));
    write(&d.path().join("cwd"), "gen/deep/b.rs", &"x".repeat(1024));
    let out = wj_in(&d, "clean --generated");
    assert!(out.contains("would remove gen/ (3 KiB)"), "{out}");
}

// --- `wj new` ------------------------------------------------------------------------------------------------------

#[test]
fn a_new_project_is_a_git_repository_when_git_is_there() {
    let d = TempDir::new().unwrap();
    let has_git = Command::new("git")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success());
    let o = Command::new(env!("CARGO_BIN_EXE_wj"))
        .args(["new", "fresh"])
        .current_dir(d.path())
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(d.path().join("fresh/.git").is_dir(), has_git);
}

// --- `wj update` ---------------------------------------------------------------------------------------------------

/// `wj ARGS` with stand-ins for `curl` (answers with a release `tag` whose notes have `notes` lines) and `cargo` (writes
/// down how it was called); the output, whether it succeeded, and the calls of `cargo`.
#[cfg(unix)]
fn update(line: &str, tag: &str, notes: usize, tools: &str) -> (String, bool, String) {
    use std::os::unix::fs::PermissionsExt;
    let d = TempDir::new().unwrap();
    let body = vec!["note"; notes].join("\\n");
    let release = format!(
        r#"{{"tag_name":"{tag}","name":"r","html_url":"https://example.test/r","body":"{body}"}}"#
    );
    let answer = write(d.path(), "answer.json", &release);
    let calls = d.path().join("calls");
    let ends = |tool: &str| i32::from(tools.contains(&format!("{tool} fails")));
    let curl = format!(
        "#!/bin/sh\n/bin/cat '{}'\nexit {}\n",
        answer.display(),
        ends("curl")
    );
    let cargo = format!(
        "#!/bin/sh\necho \"$@\" >> '{}'\nexit {}\n",
        calls.display(),
        ends("cargo")
    );
    for (name, text) in [("bin/curl", curl), ("bin/cargo", cargo)] {
        let tool = write(d.path(), name, &text);
        std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let o = Command::new(env!("CARGO_BIN_EXE_wj"))
        .args(args(line))
        .env("PATH", d.path().join("bin"))
        .env("HOME", d.path())
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    );
    (
        text,
        o.status.success(),
        std::fs::read_to_string(calls).unwrap_or_default(),
    )
}

/// This version with `change` applied to its three numbers.
#[cfg(unix)]
fn version(change: impl Fn(&mut [u32; 3])) -> String {
    let mut v = [0; 3];
    for (n, part) in env!("CARGO_PKG_VERSION").split('.').enumerate().take(3) {
        v[n] = part.parse().unwrap();
    }
    change(&mut v);
    format!("v{}.{}.{}", v[0], v[1], v[2])
}

#[cfg(unix)]
#[test]
fn update_check_names_a_newer_release_and_installs_nothing() {
    for (notes, cut) in [(4, false), (5, false), (6, true)] {
        let (out, ok, calls) = update("update --check", &version(|v| v[1] += 1), notes, "");
        assert!(ok && out.contains("New version available"), "{out}");
        assert_eq!(
            out.lines().any(|l| l.trim() == "..."),
            cut,
            "{notes} lines of notes: {out}"
        );
        assert_eq!(calls, "");
    }
}

#[cfg(unix)]
#[test]
fn update_compares_versions_number_by_number() {
    let same = version(|_| {});
    let short = same.rsplit_once('.').unwrap().0.to_string();
    let older = version(|v| {
        v[1] -= 1;
        v[2] += 9;
    });
    for (tag, newer) in [
        (version(|v| v[2] += 1), true),
        (format!("{same}.1"), true),
        (same, false),
        (short, false),
        (older, false),
    ] {
        let (out, ok, _) = update("update --check", &tag, 1, "");
        assert!(ok, "{out}");
        assert_eq!(out.contains("New version available"), newer, "{tag}: {out}");
        assert_eq!(out.contains("Already up to date"), !newer, "{tag}: {out}");
    }
}

#[cfg(unix)]
#[test]
fn update_installs_through_cargo_and_reports_what_failed() {
    let newer = version(|v| v[0] += 1);
    let (out, ok, calls) = update("update", &newer, 1, "");
    assert!(ok && out.contains("Successfully updated"), "{out}");
    assert_eq!(calls, "install windjammer --force\n");
    let (out, ok, _) = update("update", &newer, 1, "cargo fails");
    assert!(!ok && out.contains("cargo install failed"), "{out}");
    let (out, ok, calls) = update("update", &newer, 1, "curl fails");
    assert!(
        !ok && out.contains("Failed to fetch release information"),
        "{out}"
    );
    assert_eq!(calls, "");
}

// --- diagnostics of several inputs ----------------------------------------------------------------------------------

#[test]
fn the_agent_layout_is_the_one_the_option_names() {
    assert!(stdin_diagnostics::agent_layout(&args(
        "run --error-format agent m.wj"
    )));
    assert!(stdin_diagnostics::agent_layout(&args(
        "run --error-format=agent m.wj"
    )));
    assert!(!stdin_diagnostics::agent_layout(&args(
        "run agent --error-format human"
    )));
}

#[test]
fn each_line_goes_to_the_diagnostics_only_when_it_has_their_whole_shape() {
    let kept = |line: &str, agent: bool| {
        let s = stdin_diagnostics::split(&format!("{line}\n"), agent, None);
        assert_eq!(
            s.diagnostics.is_empty(),
            !s.rest.is_empty(),
            "{line}: in one of the two"
        );
        !s.diagnostics.is_empty()
    };
    for line in [
        "m.wj:3:5: warning W0002: unused",
        "m.wj:3:5: error WJ0003: mismatch",
    ] {
        assert!(kept(line, true), "{line}");
    }
    for line in [
        "m.wj:x:5: warning W0002: unused", // no line number
        "m.wj::5: warning W0002: unused",
        "m.wj:3:x: warning W0002: unused", // no column
        "m.wj:3:5: hello",
        "warning[]x", // no code and no space after it
        "warning[W0002]x",
        "warning: the disk is nearly full", // no code at the end
        "read [W1 of the notes",
        "warning: see [W1 of the notes",
        "values: [1, 2]",
        "error: [1, 2]",
    ] {
        assert!(!kept(line, true), "{line}");
        assert!(!kept(line, false), "{line}");
    }
}

#[test]
fn the_note_about_lints_stays_with_the_diagnostics() {
    let note = "note: these lints do not stop `wj run`: `wj check` lists them\n";
    let short = "warning[W0016] no body: main.wj 13:13\n";
    let block = "warning: no body [W0016]\n  --> main.wj:13:13\n\n";
    let s = stdin_diagnostics::split(&format!("{block}{note}out\n"), false, None);
    assert_eq!(
        (s.diagnostics.as_str(), s.rest.as_str()),
        (format!("{block}{note}").as_str(), "out\n")
    );
    assert_eq!(
        stdin_diagnostics::split(&format!("{note}{short}"), false, None).rest,
        ""
    );
}

#[test]
fn a_text_option_without_a_value_is_no_input() {
    assert_eq!(stdin_text::count(&args("run m.wj --stdin-text")), 0);
    assert_eq!(
        stdin_text::count(&args(
            "run --stdin-text a --stdin-text=b m.wj -- --stdin-text c"
        )),
        2
    );
}

// --- agent mode ----------------------------------------------------------------------------------------------------

/// Records what reaches it and how often it is flushed.
#[derive(Clone, Default)]
struct Sink(std::rc::Rc<std::cell::RefCell<(Vec<u8>, usize)>>);

impl std::io::Write for Sink {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.borrow_mut().0.extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.0.borrow_mut().1 += 1;
        Ok(())
    }
}

#[test]
fn a_long_line_is_cut_between_characters() {
    use std::io::Write;
    let sink = Sink::default();
    let mut b = agent_wrap::Budget::new(sink.clone(), 4);
    // one byte, then two-byte characters: the limit falls inside a character
    writeln!(b, "a{}", "é".repeat(agent_wrap::MAX_LINE)).unwrap();
    let _ = b.finish();
    let out = String::from_utf8(sink.0.borrow().0.clone()).expect("whole characters only");
    assert!(
        out.starts_with(&format!(
            "a{} [wj: line cut, ",
            "é".repeat(agent_wrap::MAX_LINE / 2 - 1)
        )),
        "{out}"
    );
}

#[test]
fn a_flush_reaches_the_reader() {
    use std::io::Write;
    let sink = Sink::default();
    let mut b = agent_wrap::Budget::new(sink.clone(), 4);
    b.flush().unwrap();
    assert_eq!(sink.0.borrow().1, 1);
}

#[test]
fn agent_mode_is_off_for_an_empty_or_zero_setting() {
    for (value, on) in [("1", true), ("yes", true), ("0", false), ("", false)] {
        let env = |k: &str| (k == "WJ_AGENT").then(|| value.to_string());
        assert_eq!(
            agent_wrap::agent_mode(&args("run m.wj"), &env),
            on,
            "WJ_AGENT={value:?}"
        );
    }
}

// --- watch mode ----------------------------------------------------------------------------------------------------

#[test]
fn watch_sees_sources_and_manifests_outside_output_and_hidden_directories() {
    let d = TempDir::new().unwrap();
    for f in [
        "a.wj",
        "wj.toml",
        "wj.lock",
        "native/b.rs",
        "notes.txt",
        ".hidden/c.wj",
        "build/d.wj",
        "node_modules/e.wj",
    ] {
        write(d.path(), f, "x");
    }
    let seen: Vec<PathBuf> = watch::snapshot(d.path()).into_keys().collect();
    assert_eq!(
        seen,
        ["a.wj", "native/b.rs", "wj.lock", "wj.toml"].map(|f| d.path().join(f))
    );
}

#[test]
fn watch_follows_the_project_or_else_the_directory_of_the_file() {
    let d = TempDir::new().unwrap();
    let alone = write(d.path(), "alone/m.wj", "x");
    assert_eq!(watch::watch_root(Some(&alone)), d.path().join("alone"));
    write(
        d.path(),
        "p/wj.toml",
        "[package]\nname = \"p\"\nversion = \"0.1.0\"\n",
    );
    let inside = write(d.path(), "p/src/m.wj", "x");
    assert_eq!(watch::watch_root(Some(&inside)), d.path().join("p"));
}

/// `watch` on its own thread (it re-runs this test program with `line`), so a loop that does not end fails the test.
fn watched(root: &Path, line: &str, max_runs: usize) -> std::sync::mpsc::Receiver<i32> {
    let (tx, rx) = std::sync::mpsc::channel();
    let (root, line) = (root.to_path_buf(), args(line));
    std::thread::spawn(move || tx.send(watch::watch(&root, line, Some(max_runs))));
    rx
}

#[test]
fn watch_ends_with_the_status_of_the_last_run() {
    let d = TempDir::new().unwrap();
    let limit = Duration::from_secs(60);
    assert_eq!(
        watched(d.path(), "--exact no::such::test", 1).recv_timeout(limit),
        Ok(0)
    );
    assert_eq!(
        watched(d.path(), "--no-such-option", 1).recv_timeout(limit),
        Ok(101)
    );
}

#[test]
fn watch_runs_again_after_a_change() {
    let d = TempDir::new().unwrap();
    write(d.path(), "a.wj", "");
    let done = watched(d.path(), "--exact no::such::test", 2);
    assert!(
        done.recv_timeout(Duration::from_secs(2)).is_err(),
        "one run is not two: it waits for a change"
    );
    write(d.path(), "a.wj", "changed");
    assert_eq!(done.recv_timeout(Duration::from_secs(60)), Ok(0));
}

// --- `wj eval` scratch files and small helpers ----------------------------------------------------------------------

#[test]
fn every_evaluated_program_has_its_own_directory_and_leaves_none() {
    let d = TempDir::new().unwrap();
    write(
        d.path(),
        "wj.toml",
        "[package]\nname = \"p\"\nversion = \"0.1.0\"\n",
    );
    let files = ["1", "2"].map(|text| eval::write_script(d.path(), text).unwrap());
    assert_ne!(files[0], files[1]);
    assert_eq!(std::fs::read_to_string(&files[0]).unwrap(), "1");
    for f in &files {
        eval::remove(f);
        assert!(!f.parent().unwrap().exists());
    }
}

#[test]
fn a_path_is_written_for_toml_with_forward_slashes_and_no_verbatim_prefix() {
    let toml = |p: &str| windjammer::test_runner::path_to_toml_string(Path::new(p));
    assert_eq!(toml(r"\\?\C:\work\p"), "C:/work/p");
    assert_eq!(toml("/work/p"), "/work/p");
}

#[test]
fn the_positional_test_options_reach_their_fields() {
    let o = windjammer::TestRunOptions::from_legacy(
        Some(Path::new("t")),
        Some("name"),
        true,
        false,
        true,
    );
    let p = windjammer::TestRunOptions::from_legacy(None, None, false, true, false);
    assert_eq!(
        (
            o.path.as_deref(),
            o.filter.as_deref(),
            o.nocapture,
            o.parallel,
            o.json
        ),
        (Some(Path::new("t")), Some("name"), true, false, true)
    );
    assert_eq!(
        (p.path, p.filter, p.nocapture, p.parallel, p.json),
        (None, None, false, true, false)
    );
}
