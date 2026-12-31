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
    feature = "interpreter_tests",
))]

//! Parity: `x + (y + z)` and `x * (y * z)` print the same in the interpreter and in the
//! compiled program. Float `+` and `*` are not associative, so compiled output differs if
//! codegen drops the parentheses on a same-operator right operand.

use std::fs;
use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

const WJ: &str = env!("CARGO_BIN_EXE_wj");

fn write_files(dir: &Path, files: &[(&str, &str)]) {
    fs::create_dir_all(dir).unwrap();
    for (name, body) in files {
        fs::write(dir.join(name), body).unwrap();
    }
}

fn interpreted(dir: &Path) -> String {
    let o = Command::new(WJ)
        .args(["run", "--interpret", "--no-lint"])
        .arg(dir.join("main.wj"))
        .output()
        .expect("wj run --interpret");
    assert!(o.status.success(), "interpreter failed:\n{}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).to_string()
}

/// Build `dir` to Rust, compile `main.rs` with rustc (declaring the sibling modules at the
/// crate root), run it, and return its stdout.
fn compiled(dir: &Path, modules: &[&str]) -> String {
    let tmp = TempDir::new().unwrap();
    let out = tmp.path().join("out");
    let b = Command::new(WJ)
        .arg("build")
        .arg(dir)
        .arg("-o")
        .arg(&out)
        .args(["--no-cargo", "--no-lint"])
        .output()
        .expect("wj build");
    assert!(b.status.success(), "wj build failed:\n{}", String::from_utf8_lossy(&b.stderr));
    let main_rs = fs::read_to_string(out.join("main.rs")).expect("main.rs");
    let decls: String = modules.iter().map(|m| format!("#[path = \"{m}.rs\"] mod {m};\n")).collect();
    fs::write(out.join("root.rs"), format!("{decls}{main_rs}")).unwrap();
    let bin = tmp.path().join("prog");
    let c = Command::new("rustc")
        .arg(out.join("root.rs"))
        .arg("-o")
        .arg(&bin)
        .args(["--edition", "2021", "-A", "warnings"])
        .output()
        .expect("rustc");
    assert!(c.status.success(), "generated Rust does not compile:\n{}", String::from_utf8_lossy(&c.stderr));
    let r = Command::new(&bin).output().unwrap();
    assert!(r.status.success());
    String::from_utf8_lossy(&r.stdout).to_string()
}

#[test]
fn same_operator_right_nesting_matches_interpreter_for_f32_add_and_mul() {
    let tmp = TempDir::new().unwrap();
    write_files(
        tmp.path(),
        &[(
            "main.wj",
            r#"
fn add_right(x: f32, y: f32, z: f32) -> f32 {
    x + (y + z)
}

fn mul_right(x: f32, y: f32, z: f32) -> f32 {
    x * (y * z)
}

fn main() {
    println("${add_right(16777216.0, 1.0, 1.0)}")
    println("${mul_right(0.0009999871253967285, 0.00010000000474974513, 0.00010000000474974513)}")
}
"#,
        )],
    );
    let want = interpreted(tmp.path());
    assert_eq!(want.lines().next().unwrap().trim(), "16777218");
    assert_eq!(compiled(tmp.path(), &[]), want);
}
