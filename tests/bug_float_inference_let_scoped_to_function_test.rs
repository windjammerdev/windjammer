use std::process::Command;

fn compile_wj_to_rs(source: &str) -> (bool, String, String) {
    let dir = tempfile::tempdir().expect("create temp dir");
    let input = dir.path().join("test.wj");
    std::fs::write(&input, source).expect("write test.wj");
    let output = dir.path().join("output");
    std::fs::create_dir_all(&output).expect("create output dir");

    let result = Command::new(env!("CARGO_BIN_EXE_wj"))
        .args(["build", input.to_str().unwrap(), "--no-cargo", "-o"])
        .arg(output.to_str().unwrap())
        .output()
        .expect("run wj");

    let success = result.status.success();
    let stderr = String::from_utf8_lossy(&result.stderr).to_string();
    let generated = if success {
        std::fs::read_to_string(output.join("test.rs")).unwrap_or_default()
    } else {
        String::new()
    };
    (success, generated, stderr)
}

/// Text of the generated function `name`, up to the next top-level `fn`.
fn fn_text<'a>(rs: &'a str, name: &str) -> &'a str {
    let start = rs
        .find(&format!("fn {name}("))
        .unwrap_or_else(|| panic!("fn {name} not found in:\n{rs}"));
    let rest = &rs[start..];
    let end = rest[3..].find("\nfn ").map(|i| i + 3).unwrap_or(rest.len());
    &rest[..end]
}

/// A typed `let rate: f32` in one function must not make an untyped `rate` in another function f32.
#[test]
fn test_untyped_float_let_not_typed_by_same_name_in_other_function() {
    let source = r#"
fn typed() {
    let rate: f32 = 0.1
    let scaled = rate * 2.0
    println("{}", scaled)
}
fn untyped() {
    let rate = 0.5
    let scaled = rate * 2.0
    println("{}", scaled)
}
fn main() {
    typed()
    untyped()
}
"#;
    let (ok, rs, stderr) = compile_wj_to_rs(source);
    assert!(ok, "build failed: {stderr}");
    assert!(fn_text(&rs, "typed").contains("f32"), "typed fn must be f32:\n{rs}");
    let untyped = fn_text(&rs, "untyped");
    assert!(
        !untyped.contains("f32"),
        "untyped `rate` must not inherit f32 from another function:\n{untyped}"
    );
}

/// Control: within one function a typed `let` still types later uses of that name.
#[test]
fn test_same_function_typed_let_still_types_later_uses() {
    let source = r#"
fn only() {
    let rate: f32 = 0.1
    let scaled = rate * 2.0
    println("{}", scaled)
}
fn main() {
    only()
}
"#;
    let (ok, rs, stderr) = compile_wj_to_rs(source);
    assert!(ok, "build failed: {stderr}");
    assert!(
        fn_text(&rs, "only").contains("2.0_f32") || fn_text(&rs, "only").contains("2_f32"),
        "later use in the same function must stay f32:\n{rs}"
    );
}
