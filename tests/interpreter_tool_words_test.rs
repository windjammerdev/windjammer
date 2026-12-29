//! The words the interpreter's own tools take are read once into an enum: the modes of `--caps`, the names of
//! `--limits`, the engine of `WJ_TEST_ENGINE`, and the error kinds of an effect log. A word there is not is refused
//! with the words there are, and never read as a default.
//!
//! The test switches of debug builds have their tests beside the enum (`src/interpreter/mutants.rs`).

use std::fs;
use std::path::Path;
use std::process::Command;

const WJ: &str = env!("CARGO_BIN_EXE_wj");

/// Reads a file of its own project.
const READS: &str = "use std::fs\n\nfn main() {\n    match fs::read_to_string(\"d.txt\") {\n        Ok(s) => println(\"read ${s}\"),\n        Err(e) => println(\"failed\"),\n    }\n}\n";

/// One wj command in `dir`: exit status, and both outputs together.
fn wj(dir: &Path, args: &[&str], env: &[(&str, &str)]) -> (i32, String) {
    let mut c = Command::new(WJ);
    c.args(args)
        .current_dir(dir)
        .env_remove("WJ_CAPS")
        .env_remove("WJ_TEST_ENGINE");
    for (k, v) in env {
        c.env(k, v);
    }
    let o = c.output().expect("run wj");
    let text = [o.stdout, o.stderr].concat();
    (
        o.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&text).into_owned(),
    )
}

/// A project whose program reads `d.txt`, with one passing test.
fn project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("m.wj"), READS).unwrap();
    fs::write(dir.path().join("d.txt"), "words").unwrap();
    fs::create_dir(dir.path().join("t")).unwrap();
    let test = "@test\nfn test_a() {\n    assert(true)\n}\n";
    fs::write(dir.path().join("t/a_test.wj"), test).unwrap();
    dir
}

/// The command does not run the program and names every word it takes.
fn assert_refused((code, out): (i32, String), word: &str, known: &[&str]) {
    assert_ne!(code, 0, "`{word}` was accepted:\n{out}");
    assert!(!out.contains("read words"), "the program ran:\n{out}");
    for w in known.iter().chain([&word]) {
        assert!(out.contains(w), "`{w}` is not in the message:\n{out}");
    }
}

#[test]
fn an_unknown_capability_mode_is_refused() {
    let dir = project();
    let modes = ["enforce", "warn", "off"];
    for word in ["warm", "Warn", "disabled"] {
        let by_flag = ["run", "--interpret", "--caps", word, "m.wj"];
        assert_refused(wj(dir.path(), &by_flag, &[]), word, &modes);
        let by_env = ["run", "--interpret", "m.wj"];
        let env = [("WJ_CAPS", word)];
        assert_refused(wj(dir.path(), &by_env, &env), word, &modes);
    }
    for word in modes {
        let (code, out) = wj(
            dir.path(),
            &["run", "--interpret", "--caps", word, "m.wj"],
            &[],
        );
        assert_eq!((code, out.trim()), (0, "read words"), "{word}");
    }
}

#[test]
fn an_unknown_limit_is_refused() {
    let dir = project();
    let limits = ["fuel", "wall", "output", "calls", "mem"];
    let run = |limit: &str| {
        let args = ["run", "--interpret", "--limits", limit, "m.wj"];
        wj(dir.path(), &args, &[])
    };
    assert_refused(run("speed=1"), "speed", &limits);
    for name in limits {
        let (code, out) = run(&format!("{name}=1000000"));
        assert_eq!((code, out.trim()), (0, "read words"), "{name}");
    }
}

/// `wj test --interpret` compares engines by this variable: a misspelled engine would compare one with itself.
#[test]
fn an_unknown_test_engine_is_refused() {
    let dir = project();
    let run = |engine: &str| {
        wj(
            dir.path(),
            &["test", "--interpret", "t"],
            &[("WJ_TEST_ENGINE", engine)],
        )
    };
    let engines = ["walker", "resolved"];
    assert_refused(run("wlaker"), "wlaker", &engines);
    for engine in engines.iter().chain([&""]) {
        let (code, out) = run(engine);
        assert_eq!(code, 0, "`{engine}`:\n{out}");
        assert!(out.contains("1 passed; 0 failed"), "`{engine}`:\n{out}");
    }
}

/// The logged result of the read, replaced by an error of `kind`.
fn replay_with_kind(dir: &Path, kind: &str) -> (i32, String) {
    let log = fs::read_to_string(dir.join("run.log")).unwrap();
    let (header, event) = log.split_once('\n').unwrap();
    let mut event: serde_json::Value = serde_json::from_str(event.trim()).unwrap();
    event["result"] =
        serde_json::json!({ "rt_error": { "kind": kind, "code": 7, "message": "boom" } });
    fs::write(dir.join("edited.log"), format!("{header}\n{event}\n")).unwrap();
    let args = ["run", "--interpret", "--replay", "edited.log", "m.wj"];
    wj(dir, &args, &[])
}

#[test]
fn an_unknown_error_kind_in_an_effect_log_is_refused() {
    let dir = project();
    let record = ["run", "--interpret", "--record", "run.log", "m.wj"];
    assert_eq!(wj(dir.path(), &record, &[]).0, 0);
    let kinds = [
        ("panic", 101),
        ("unsupported", 2),
        ("semantic", 1),
        ("denied", 126),
        ("limit", 124),
        ("exit", 7),
    ];
    for (kind, status) in kinds {
        let (code, out) = replay_with_kind(dir.path(), kind);
        assert_eq!(code, status, "{kind}:\n{out}");
    }
    let known = kinds.map(|(kind, _)| kind);
    assert_refused(replay_with_kind(dir.path(), "pannic"), "pannic", &known);
}
