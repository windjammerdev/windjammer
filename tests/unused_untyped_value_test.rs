//! SPEC-STMT-014 over values whose type no declaration gives: an index, a field, an arithmetic expression or a
//! literal is a value whatever its type, so at the end of a loop body or of an `if` without `else` it is WJ0003 in
//! `wj check`, `wj run --interpret` and `wj build` (every backend: the build stops before it generates code) alike.
//! The case that made the engines disagree is a `match` over indexes: rustc refused it with E0308 and the interpreter
//! ran it.
//!
//! Oracle: the compiled build, whose rustc refuses the same `match` with E0308 when wj lets it through.

use std::path::PathBuf;
use std::process::{Command, Output};

const WJ: &str = env!("CARGO_BIN_EXE_wj");

struct Project {
    _tmp: tempfile::TempDir,
    root: PathBuf,
}

fn text(o: &Output) -> String {
    format!("status {:?}\n--- stdout\n{}\n--- stderr\n{}", o.status.code(), String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
}

/// A project whose loop body ends, when `i == 1`, with `tail` (line 10, column 13). Nothing declares the type of
/// `v[0]` or `ps[0].x`: `vec!` gives the vectors no written element type.
fn project(tail: &str) -> Project {
    let tmp = tempfile::TempDir::new().unwrap();
    let root = tmp.path().join("app");
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(root.join("wj.toml"), "[package]\nname = \"app\"\nversion = \"0.1.0\"\n").unwrap();
    let main = format!(
        "struct P {{ x: int }}\n\nfn main() {{\n    let v = vec![1, 2]\n    let ps = vec![P {{ x: 3 }}]\n    let mut i = 0\n    while i < 2 {{\n        i += 1\n        if i == 1 {{\n            {tail}\n        }}\n    }}\n    println(\"done ${{i}} ${{v.len()}} ${{ps.len()}}\")\n}}\n"
    );
    std::fs::write(root.join("src/main.wj"), main).unwrap();
    Project { _tmp: tmp, root }
}

impl Project {
    fn wj(&self, args: &[&str]) -> Output {
        Command::new(WJ).args(args).current_dir(&self.root).env_remove("WJ_CAPS").output().unwrap()
    }

    fn build(&self, target: &str) -> Output {
        let out = self.root.join(format!("out-{target}"));
        self.wj(&["build", ".", "--target", target, "-o", out.to_str().unwrap(), "--no-cargo"])
    }
}

/// Check, the interpreter and the build for every backend refuse `tail` on the same program with one WJ0003 for the
/// `if` without `else` at each of the values at `columns` of line 10, and none runs it.
fn refused_everywhere(tail: &str, columns: &[usize]) {
    let p = project(tail);
    let mut runs = vec![
        ("check".to_string(), p.wj(&["check", "."])),
        ("interpret".to_string(), p.wj(&["run", "--interpret", "--no-lint"])),
    ];
    for target in ["rust", "go", "javascript"] {
        runs.push((format!("build --target {target}"), p.build(target)));
    }
    for (engine, o) in runs {
        let t = text(&o);
        assert!(!o.status.success(), "{engine} accepted `{tail}`:\n{t}");
        assert_eq!(t.matches("error[WJ0003]").count(), columns.len(), "{engine}: WJ0003 for `{tail}`:\n{t}");
        assert!(t.contains("an `if` without `else` ends with a value, and nothing uses it"), "{engine}:\n{t}");
        for col in columns {
            assert!(t.contains(&format!("src/main.wj:10:{col}")), "{engine}: at column {col}:\n{t}");
        }
        assert!(!t.contains("done "), "{engine} ran `{tail}`:\n{t}");
    }
}

#[test]
fn a_match_over_indexes_is_a_value() {
    refused_everywhere("match i { 1 => v[0], _ => v[1] }", &[13]);
}

#[test]
fn an_index_is_a_value() {
    refused_everywhere("v[0]", &[13]);
}

#[test]
fn a_field_is_a_value() {
    refused_everywhere("ps[0].x", &[13]);
}

#[test]
fn an_if_of_indexes_gives_their_value() {
    refused_everywhere("if i > 0 { v[0] } else { v[1] }", &[24, 38]);
}

#[test]
fn arithmetic_on_an_index_is_a_value() {
    refused_everywhere("v[0] * 2", &[13]);
}

#[test]
fn a_literal_is_a_value() {
    refused_everywhere("7", &[13]);
}
