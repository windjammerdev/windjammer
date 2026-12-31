#![cfg(any(
    not(any(
        feature = "parser_tests",
        feature = "analyzer_tests",
        feature = "codegen_tests",
        feature = "interpreter_tests",
        feature = "conformance_tests",
        feature = "integration_tests",
    )),
    feature = "codegen_tests",
))]

//! `s = s + s` on owned text: Rust's `+` takes its left operand by value, so `s + &s` borrows a moved value
//! (E0382) while the interpreter runs the program. The left operand is copied when the right one reads the same
//! place (`s.clone() + &s`): a local, an owned parameter, a field and a list element. Both engines must agree.

#[path = "common/test_utils.rs"]
mod test_utils;

use std::path::Path;
use std::process::Command;

const CASES: &[(&str, &str, &str)] = &[
    (
        "local doubled in a loop",
        r#"fn doubled(piece: string, times: int) -> string {
    let mut s = piece
    let mut i = 0
    while i < times {
        s = s + s
        i = i + 1
    }
    s
}
fn main() { println("${doubled("ab", 2)}") }
"#,
        "abababab",
    ),
    (
        "owned parameter added to itself",
        r#"fn twice(piece: string) -> string {
    piece + piece
}
fn main() { println("${twice("xy")}") }
"#,
        "xyxy",
    ),
    (
        "local read again after the sum",
        r#"fn main() {
    let s = "ab"
    let t = s + s
    println("${t} ${s}")
}
"#,
        "abab ab",
    ),
    (
        "field added to itself",
        r#"struct Tag {
    name: string,
}
impl Tag {
    fn twice(self) -> string {
        self.name + self.name
    }
    fn grow(self) {
        self.name = self.name + self.name
    }
}
fn main() {
    let mut t = Tag { name: "q" }
    let w = t.twice()
    t.grow()
    println("${w} ${t.name}")
}
"#,
        "qq qq",
    ),
    (
        "list element added to itself",
        r#"fn main() {
    let mut v: Vec<string> = ["ab", "c"]
    v[0] = v[0] + v[0]
    println("${v[0]} ${v[1]}")
}
"#,
        "abab c",
    ),
];

fn run(cmd: &mut Command) -> (bool, String) {
    let out = cmd.output().expect("spawn");
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr),
    )
}

fn interpreted(dir: &Path) -> String {
    let (ok, out) = run(Command::new(test_utils::wj_binary())
        .args(["run", "--interpret", "main.wj"])
        .current_dir(dir));
    assert!(ok, "interpreter failed:\n{out}");
    out.lines()
        .filter(|l| {
            !l.is_empty()
                && !l.contains("warn")
                && !l.contains("-->")
                && !l.starts_with(' ')
                && !l.starts_with("note")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn emitted(dir: &Path) -> String {
    let out_dir = dir.join("out");
    let _ = std::fs::remove_dir_all(&out_dir);
    let (ok, out) = run(Command::new(test_utils::wj_binary())
        .args(["build", "main.wj", "-o", "out", "--no-cargo"])
        .current_dir(dir));
    assert!(ok, "wj build failed:\n{out}");
    std::fs::read_to_string(out_dir.join("main.rs")).expect("generated main.rs")
}

fn compiled(dir: &Path, rs: &str) -> Result<String, String> {
    let main_rs = dir.join("out").join("main.rs");
    let (ok, diag) = run(Command::new("rustc")
        .args(["--edition", "2021", "-A", "warnings", "-o"])
        .arg(dir.join("prog"))
        .arg(&main_rs));
    if !ok {
        return Err(format!("rustc rejected the generated Rust:\n{diag}\n{rs}"));
    }
    let (ok, stdout) = run(&mut Command::new(dir.join("prog")));
    if !ok {
        return Err(format!("compiled program failed:\n{stdout}\n{rs}"));
    }
    Ok(stdout.trim().to_string())
}

/// `<place> + &<place>` with the same place on both sides, the left not copied first (a left ending in a copy is fine).
fn moves_then_borrows_same_place(rs: &str) -> Option<String> {
    rs.lines().map(str::trim).find_map(|line| {
        let (_, sum) = line.split_once(" = ").unwrap_or(("", line));
        let sum = sum.trim_end_matches(';');
        let (l, r) = sum.split_once(" + &")?;
        let l = l.trim_start_matches('&');
        (!l.is_empty() && l == r && !l.ends_with(".clone()")).then(|| line.to_string())
    })
}

#[test]
fn self_concat_compiles_and_matches_the_interpreter() {
    let mut failures = Vec::new();
    for (name, src, want) in CASES {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("main.wj"), src).unwrap();
        let interp = interpreted(dir.path());
        if interp != *want {
            failures.push(format!(
                "[{name}] interpreted {interp:?} != expected {want:?}"
            ));
        }
        let rs = emitted(dir.path());
        if let Some(line) = moves_then_borrows_same_place(&rs) {
            failures.push(format!(
                "[{name}] the left operand is moved and the same place borrowed: `{line}`"
            ));
        }
        match compiled(dir.path(), &rs) {
            Ok(got) if got == interp => {}
            Ok(got) => failures.push(format!(
                "[{name}] compiled {got:?} != interpreted {interp:?}"
            )),
            Err(e) => failures.push(format!("[{name}] {e}")),
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

#[test]
fn self_concat_copies_the_left_operand() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("main.wj"), CASES[0].1).unwrap();
    let rs = emitted(dir.path());
    // `s.clone() + &s` or a `format!` of both: either way `s` is not moved and then borrowed
    assert_eq!(moves_then_borrows_same_place(&rs), None, "the left operand is moved, then borrowed:\n{rs}");
}

#[test]
fn moves_then_borrows_detector_sees_the_bad_shapes() {
    assert!(moves_then_borrows_same_place("        s = s + &s;").is_some());
    assert!(moves_then_borrows_same_place("    piece + &piece").is_some());
    assert!(moves_then_borrows_same_place("    v[0] = &v[0] + &v[0];").is_some());
    assert!(moves_then_borrows_same_place("        s = s.clone() + &s;").is_none());
    assert!(
        moves_then_borrows_same_place("        self.name.clone() + &self.name.clone()").is_none()
    );
    assert!(moves_then_borrows_same_place("    a + &b").is_none());
}
