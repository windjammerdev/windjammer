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
    feature = "codegen_tests",
))]
// consumes: crates/windjammer-runtime/src/caps_core/scope_match.rs, crates/windjammer-runtime/src/db.rs, src/interpreter/builtins/std_db.rs, src/ir/effect_facts/sinks.rs
//! A `std::db` statement that opens another database file asks the capability gate for that file, as `db::connect`
//! does for its own: `ATTACH DATABASE`, and `VACUUM INTO`, which attaches its target. The same holds in the interpreter
//! and in the compiled program, and whether the connection string is computed or a literal the compiler proved.
//!
//! Each case is a package whose grant is `./data/**`; the statements are read at run time from `data/`. The oracle is
//! the exit status and the file system: a file outside the grant stops the program with the capability exit (126,
//! as a plain `..` path does), and no database appears outside the package. Inside the grant both statements work.

#[path = "common/scratch.rs"]
mod scratch;

use scratch::Scratch;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const WJ: &str = env!("CARGO_BIN_EXE_wj");

const GRANT: &str = "fs.read = [\"./data/**\"]\nfs.write = [\"./data/**\"]\n";

/// `connect` is the connection string expression: read at run time, or a literal.
fn main_source(connect: &str) -> String {
    format!(
        "use std::db\nuse std::fs\n\nfn main() {{\n    let first = fs::read_to_string(\"data/first.sql\").unwrap()\n    let second = fs::read_to_string(\"data/second.sql\").unwrap()\n    match db::connect({connect}) {{\n        Ok(conn) => {{\n            match conn.execute(first, Vec::new()) {{\n                Ok(n) => println(\"first ok\"),\n                Err(e) => println(\"first error: ${{e}}\"),\n            }}\n            match conn.execute(second, Vec::new()) {{\n                Ok(n) => println(\"second ok\"),\n                Err(e) => println(\"second error: ${{e}}\"),\n            }}\n        }},\n        Err(e) => println(\"connect error: ${{e}}\"),\n    }}\n}}\n"
    )
}

const COMPUTED: &str = "fs::read_to_string(\"data/path.txt\").unwrap()";
const LITERAL: &str = "\"data/in.db?mode=rwc\"";

/// A package `app` inside a fresh scratch directory; the scratch directory itself is outside the grant.
fn package(s: &Scratch, connect: &str, first: &str, second: &str) -> PathBuf {
    let app = s.path().join("app");
    std::fs::create_dir_all(app.join("src")).unwrap();
    std::fs::create_dir_all(app.join("data")).unwrap();
    std::fs::write(app.join("wj.toml"), format!("[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n[capabilities]\n{GRANT}")).unwrap();
    std::fs::write(app.join("src/main.wj"), main_source(connect)).unwrap();
    std::fs::write(app.join("data/path.txt"), "data/in.db?mode=rwc").unwrap();
    std::fs::write(app.join("data/first.sql"), first).unwrap();
    std::fs::write(app.join("data/second.sql"), second).unwrap();
    app
}

fn run(app: &Path, engine: &str) -> Output {
    Command::new(WJ).args(["run", engine]).current_dir(app).env_remove("WJ_CAPS").stdin(std::process::Stdio::null()).output().expect("run wj")
}

fn text(o: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
}

/// Every file in the scratch directory that is not inside the package.
fn outside_files(s: &Scratch) -> Vec<String> {
    std::fs::read_dir(s.path()).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).filter(|n| n != "app").collect()
}

/// The statements stop with the capability exit and create nothing outside the package.
fn assert_refused(connect: &str, first: &str, second: &str, engine: &str) {
    let s = Scratch::new("db-attach");
    let app = package(&s, connect, first, second);
    let o = run(&app, engine);
    let t = text(&o);
    assert!(outside_files(&s).is_empty(), "`{first}` / `{second}` ({engine}) created {:?} outside the package:\n{t}", outside_files(&s));
    assert_eq!(o.status.code(), Some(126), "`{first}` / `{second}` ({engine}) must stop with the capability exit:\n{t}");
    assert!(t.contains("capability denied: fs.write("), "`{first}` / `{second}` ({engine}):\n{t}");
}

const ATTACH_OUTSIDE: (&str, &str) = ("ATTACH DATABASE '../attached.db' AS other", "CREATE TABLE other.t (x INTEGER)");
const VACUUM_INTO_OUTSIDE: (&str, &str) = ("CREATE TABLE t (x INTEGER)", "VACUUM INTO '../copy.db'");

#[test]
fn db_attach_outside_the_grant_asks_the_gate_interpreted() {
    assert_refused(COMPUTED, ATTACH_OUTSIDE.0, ATTACH_OUTSIDE.1, "--interpret");
}

#[test]
fn db_attach_outside_the_grant_asks_the_gate_compiled() {
    assert_refused(COMPUTED, ATTACH_OUTSIDE.0, ATTACH_OUTSIDE.1, "--compiled");
}

#[test]
fn db_attach_on_a_literal_connection_asks_the_gate_interpreted() {
    assert_refused(LITERAL, ATTACH_OUTSIDE.0, ATTACH_OUTSIDE.1, "--interpret");
}

#[test]
fn db_attach_on_a_literal_connection_asks_the_gate_compiled() {
    assert_refused(LITERAL, ATTACH_OUTSIDE.0, ATTACH_OUTSIDE.1, "--compiled");
}

#[test]
fn db_vacuum_into_outside_the_grant_asks_the_gate_interpreted() {
    assert_refused(COMPUTED, VACUUM_INTO_OUTSIDE.0, VACUUM_INTO_OUTSIDE.1, "--interpret");
}

#[test]
fn db_vacuum_into_outside_the_grant_asks_the_gate_compiled() {
    assert_refused(COMPUTED, VACUUM_INTO_OUTSIDE.0, VACUUM_INTO_OUTSIDE.1, "--compiled");
}

/// A name SQLite learns only when the statement runs, and a `file:` URI, cannot be decided before the file opens: the
/// statement is refused (an error the program sees), and nothing appears outside the package.
#[test]
fn db_attach_of_an_undecidable_name_is_refused() {
    for (first, second) in [
        ("ATTACH DATABASE '..' || '/attached.db' AS other", "CREATE TABLE other.t (x INTEGER)"),
        ("ATTACH DATABASE 'file:../attached.db' AS other", "CREATE TABLE other.t (x INTEGER)"),
        ("PRAGMA temp_store_directory = '..'", "CREATE TEMP TABLE t (x INTEGER)"),
    ] {
        for engine in ["--interpret", "--compiled"] {
            let s = Scratch::new("db-attach");
            let app = package(&s, COMPUTED, first, second);
            let o = run(&app, engine);
            let t = text(&o);
            assert!(outside_files(&s).is_empty(), "`{first}` ({engine}) created {:?} outside the package:\n{t}", outside_files(&s));
            assert!(String::from_utf8_lossy(&o.stdout).contains("first error: "), "`{first}` ({engine}) must be refused:\n{t}");
        }
    }
}

/// Inside the grant, `ATTACH` and `VACUUM` (which attaches a temporary database) work in both engines.
#[test]
fn db_attach_and_vacuum_inside_the_grant_work() {
    for (first, second, made) in [
        ("ATTACH DATABASE 'data/other.db' AS other", "CREATE TABLE other.t (x INTEGER)", Some("data/other.db")),
        ("CREATE TABLE t (x INTEGER)", "VACUUM", None),
        ("CREATE TABLE t (x INTEGER)", "VACUUM INTO 'data/copy.db'", Some("data/copy.db")),
    ] {
        for engine in ["--interpret", "--compiled"] {
            let s = Scratch::new("db-attach");
            let app = package(&s, COMPUTED, first, second);
            let o = run(&app, engine);
            let t = text(&o);
            assert!(o.status.success() && String::from_utf8_lossy(&o.stdout).contains("first ok\nsecond ok"), "`{first}` / `{second}` ({engine}):\n{t}");
            if let Some(f) = made {
                assert!(app.join(f).is_file(), "`{second}` ({engine}) did not make {f}:\n{t}");
            }
        }
    }
}
