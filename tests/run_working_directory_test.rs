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

//! `wj.toml [run] working-directory`: the directory a project's relative paths mean when it runs.
//!
//! The default, `"manifest"`, resolves them against the manifest directory wherever `wj` starts. `"launch"` resolves
//! them against the directory the process was started in, as the operating system reports it: a `PWD` variable that
//! is missing or stale (a parent that changed directory without updating it) changes nothing. The static capability
//! pass leaves a relative literal of a `"launch"` project to the runtime gate, so the two never judge one path against
//! two different directories. Any other value, and any other key under `[run]`, is an error.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use tempfile::TempDir;

const WJ: &str = env!("CARGO_BIN_EXE_wj");

fn text(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

/// A scratch tree: `proj/` (the manifest, `main.wj`, `data/x.txt` = "from-manifest") and `work/` (the launch
/// directory, `data/x.txt` = "from-launch"). The grant reads both trees and writes `*.txt` in `work/`.
struct Tree {
    _dir: TempDir,
    root: PathBuf,
}

impl Tree {
    fn new(run_table: &str, main: &str) -> Tree {
        let dir = TempDir::new().unwrap();
        // canonical (macOS: /var is /private/var), as the process reports its own directory
        let root = std::fs::canonicalize(dir.path()).unwrap();
        for (sub, body) in [("proj", "from-manifest"), ("work", "from-launch")] {
            std::fs::create_dir_all(root.join(sub).join("data")).unwrap();
            std::fs::write(root.join(sub).join("data/x.txt"), body).unwrap();
        }
        std::fs::create_dir_all(root.join("elsewhere")).unwrap();
        let manifest = format!(
            "[package]\nname = \"rundir\"\nversion = \"0.1.0\"\n\n{run_table}[capabilities]\nfs.read = [\"./**\", \"../work/**\", \"../elsewhere/**\"]\nfs.write = [\"../work/*.txt\"]\n"
        );
        std::fs::write(root.join("proj/wj.toml"), manifest).unwrap();
        std::fs::write(root.join("proj/main.wj"), main).unwrap();
        Tree { _dir: dir, root }
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.root.join(rel)
    }
}

const READ_MAIN: &str =
    "use std::fs\n\nfn main() {\n    let text = fs::read_to_string(\"data/x.txt\") ?? \"unreadable\"\n    println(\"read: ${text}\")\n}\n";

const WRITE_MAIN: &str =
    "use std::fs\n\nfn main() {\n    if fs::write(\"out.txt\", \"x\").is_ok() {\n        println(\"wrote\")\n    }\n}\n";

const LAUNCH: &str = "[run]\nworking-directory = \"launch\"\n\n";

/// `wj <args>` started in `cwd`, with `PWD` removed (`None`) or set to a directory the process is not in.
fn wj(cwd: &Path, pwd: Option<&Path>, args: &[&str]) -> Output {
    let mut c = Command::new(WJ);
    c.args(args)
        .current_dir(cwd)
        .env("NO_COLOR", "1")
        .env_remove("WJ_AGENT")
        .env_remove("WJ_CAPS");
    match pwd {
        Some(p) => c.env("PWD", p),
        None => c.env_remove("PWD"),
    };
    c.output().unwrap()
}

fn run(t: &Tree, cwd: &str, pwd: Option<&str>) -> Output {
    let main = t.path("proj/main.wj");
    let pwd = pwd.map(|p| t.path(p));
    wj(
        &t.path(cwd),
        pwd.as_deref(),
        &["run", "--interpret", &main.to_string_lossy()],
    )
}

/// On the base `[run]` is not read: the run anchors at the manifest directory and prints "from-manifest".
#[test]
fn launch_reads_a_relative_path_from_the_launch_directory_without_pwd() {
    let t = Tree::new(LAUNCH, READ_MAIN);
    let out = run(&t, "work", None);
    assert!(out.status.success(), "{}", text(&out));
    assert!(
        text(&out).contains("read: from-launch"),
        "PWD removed:\n{}",
        text(&out)
    );
}

/// A stale `PWD` (what `Command::current_dir`, `subprocess(cwd=)` and `make -C` leave behind) is not consulted: the
/// directory comes from the operating system. On the base: "from-manifest", as above.
#[test]
fn launch_ignores_a_stale_pwd() {
    let t = Tree::new(LAUNCH, READ_MAIN);
    let out = run(&t, "work", Some("elsewhere"));
    assert!(out.status.success(), "{}", text(&out));
    assert!(
        text(&out).contains("read: from-launch"),
        "PWD names elsewhere/:\n{}",
        text(&out)
    );
}

/// The default, absent or spelled out, keeps the manifest directory from any launch directory. Green on the base too:
/// it pins the behavior the setting must not change.
#[test]
fn the_default_keeps_the_manifest_directory() {
    for table in ["", "[run]\nworking-directory = \"manifest\"\n\n"] {
        let t = Tree::new(table, READ_MAIN);
        let out = run(&t, "work", None);
        assert!(out.status.success(), "{table:?}:\n{}", text(&out));
        assert!(
            text(&out).contains("read: from-manifest"),
            "{table:?}:\n{}",
            text(&out)
        );
    }
}

/// A misspelled value or key is an error that names what is allowed, from both `wj run` and `wj check`. On the base
/// `[run]` is ignored: both runs succeed.
#[test]
fn a_bad_value_or_an_unknown_key_is_an_error() {
    for (table, expect) in [
        (
            "[run]\nworking-directory = \"lauch\"\n\n",
            "\"manifest\" or \"launch\"",
        ),
        (
            "[run]\nworking_directory = \"launch\"\n\n",
            "unknown key `working_directory` (known: working-directory)",
        ),
    ] {
        let t = Tree::new(table, READ_MAIN);
        let out = run(&t, "work", None);
        assert!(
            !out.status.success() && text(&out).contains(expect),
            "wj run, {table:?}:\n{}",
            text(&out)
        );
        let check = wj(
            &t.path("work"),
            None,
            &["check", &t.path("proj").to_string_lossy()],
        );
        assert!(
            !check.status.success() && text(&check).contains(expect),
            "wj check, {table:?}:\n{}",
            text(&check)
        );
    }
}

/// Under "launch" the static pass and the runtime gate judge `"out.txt"` against one base, the launch directory.
/// From `work/` (inside `../work/*.txt`): `wj check` passes and the run writes `work/out.txt`. From `elsewhere/`: the
/// runtime gate refuses and nothing is written. The static pass never judges the literal against `proj/`: on the base it
/// does, so `wj check` reports WJ0041 (`proj/out.txt` is outside the grant) and the run from `work/` is refused.
#[test]
fn check_and_runtime_agree_on_a_relative_path_under_launch() {
    let t = Tree::new(LAUNCH, WRITE_MAIN);
    let check = wj(
        &t.path("work"),
        None,
        &["check", &t.path("proj").to_string_lossy()],
    );
    assert!(
        check.status.success() && !text(&check).contains("WJ0041"),
        "wj check:\n{}",
        text(&check)
    );
    let explain = wj(
        &t.path("work"),
        None,
        &["explain-effects", &t.path("proj").to_string_lossy()],
    );
    assert!(
        text(&explain).contains("runtime guard"),
        "the literal is left to the runtime gate:\n{}",
        text(&explain)
    );

    let ok = run(&t, "work", None);
    assert!(
        ok.status.success() && text(&ok).contains("wrote"),
        "from work/:\n{}",
        text(&ok)
    );
    assert!(
        t.path("work/out.txt").is_file(),
        "written in the launch directory"
    );
    assert!(
        !t.path("proj/out.txt").exists(),
        "not in the manifest directory"
    );

    let refused = run(&t, "elsewhere", None);
    assert!(
        !refused.status.success() && text(&refused).contains("capability denied"),
        "from elsewhere/ the runtime gate refuses:\n{}",
        text(&refused)
    );
    assert!(
        !t.path("elsewhere/out.txt").exists(),
        "nothing written outside the grant"
    );
}

/// A relative literal for an effect the grant does not allow at all is still refused by the static pass under
/// "launch": only the directory is unknown, not whether the project may write files.
#[test]
fn launch_still_refuses_an_effect_that_is_not_granted_at_all() {
    let t = Tree::new(LAUNCH, WRITE_MAIN);
    let manifest = std::fs::read_to_string(t.path("proj/wj.toml")).unwrap();
    std::fs::write(
        t.path("proj/wj.toml"),
        manifest.replace("fs.write = [\"../work/*.txt\"]\n", ""),
    )
    .unwrap();
    let check = wj(
        &t.path("work"),
        None,
        &["check", &t.path("proj").to_string_lossy()],
    );
    assert!(
        !check.status.success()
            && text(&check).contains("WJ0040")
            && text(&check).contains("`fs.write` is not granted"),
        "wj check:\n{}",
        text(&check)
    );
}
