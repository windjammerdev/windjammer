//! `"call " + http::HttpMethod::GET` is `call GET` interpreted and compiled: the std enum has one text form,
//! `to_string`, the same as the runtime crate's `Display`.

use std::process::Command;

const MAIN: &str = "use std::http\n\nfn main() {\n    let m = http::HttpMethod::GET\n    println(\"call \" + m)\n    println(m + \" /x\")\n    let method = m + \"\"\n    println(\"${method == \\\"GET\\\"}\")\n}\n";

const VARIANTS: [&str; 7] = ["GET", "POST", "PUT", "DELETE", "PATCH", "HEAD", "OPTIONS"];

fn run_source(engine: &str, main: &str) -> Vec<String> {
    let tmp = tempfile::TempDir::new().unwrap();
    std::fs::write(tmp.path().join("main.wj"), main).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_wj"))
        .args(["run", engine, "--no-lint", "main.wj"])
        .current_dir(tmp.path())
        .output()
        .expect("wj run");
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.status.success(), "{text}");
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::to_string)
        .collect()
}

fn run(engine: &str) {
    assert_eq!(run_source(engine, MAIN), ["call GET", "GET /x", "true"]);
}

#[test]
fn a_string_plus_the_std_http_method_interpreted() {
    run("--interpret");
}

#[test]
fn a_string_plus_the_std_http_method_compiled() {
    run("--compiled");
}

#[test]
fn every_std_http_method_variant_prints_its_text_interpreted() {
    let mut src = String::from("use std::http\n\nfn main() {\n");
    for v in VARIANTS {
        src.push_str(&format!("    let m = http::HttpMethod::{v}\n    println(\"x\" + m)\n    println(m.to_string())\n"));
    }
    src.push_str("}\n");
    let want: Vec<String> = VARIANTS
        .iter()
        .flat_map(|v| [format!("x{v}"), v.to_string()])
        .collect();
    assert_eq!(run_source("--interpret", &src), want);
}

#[test]
fn a_user_enum_named_http_method_keeps_its_own_to_string_interpreted() {
    // a declared `to_string` wins over the std type's native text form
    let src = "enum HttpMethod { GET }\n\nimpl HttpMethod {\n    fn to_string(self) -> string {\n        \"mine\"\n    }\n}\n\nfn main() {\n    let m = HttpMethod::GET\n    println(\"x\" + m)\n    println(m.to_string())\n}\n";
    assert_eq!(run_source("--interpret", src), ["xmine", "mine"]);
}
