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

//! The outside formats that std modules read (`RUST_LOG`, file extensions, duration units, configuration formats, HTTP
//! methods, format types): the words that are none of the format's own get the compiled program's answer in the
//! interpreter too. The compiled program is the reference wherever it can be built here.

use std::path::Path;
use std::process::{Command, Output};
use tempfile::TempDir;

const WJ: &str = env!("CARGO_BIN_EXE_wj");

fn project(source: &str) -> TempDir {
    let dir = TempDir::new().unwrap();
    std::fs::write(dir.path().join("main.wj"), source).unwrap();
    dir
}

fn run(engine: &str, source: &str, flags: &[&str]) -> (String, bool) {
    let dir = project(source);
    let out = Command::new(WJ)
        .args(["run", engine, "--no-lint"])
        .args(flags)
        .arg("main.wj")
        .current_dir(dir.path())
        .output()
        .unwrap();
    (text(&out), out.status.success())
}

fn text(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

/// Whether cargo stopped because this machine can't reach the crate registry. A crate or a version that the registry does
/// not have is an error of what is built, and so is everything rustc reports.
fn registry_unreachable(output: &str) -> bool {
    let offline = output.contains("offline mode (via `--offline`)");
    output.contains("failed to download from `")
        || output.contains("unable to update registry `")
        || (offline && output.contains("no matching package named `"))
}

/// Ends a comparison with the compiled program where the registry its crates come from is out of reach.
fn skipped_without_registry(output: &str) -> bool {
    let skip = registry_unreachable(output);
    if skip {
        eprintln!("SKIPPED: the crate registry can't be reached, so nothing can be compiled here");
    }
    skip
}

/// Writes one line at each level, after `log.init_with_level(INFO)` when `WITH_LEVEL` is set and `log.init()` otherwise.
const LOGS: &str = r#"
use std::env
use std::log
use std::log::LogLevel

fn main() {
    if env.var("WITH_LEVEL").is_ok() {
        log.init_with_level(LogLevel::Info)
    } else {
        log.init()
    }
    log.trace("tea")
    log.debug("dew")
    log.info("ice")
    log.warn("wind")
    log.error("end")
}
"#;

/// The lines a run logged, without their time.
fn logged(mut cmd: Command, rust_log: Option<&str>, with_level: bool) -> Vec<String> {
    match rust_log {
        Some(v) => cmd.env("RUST_LOG", v),
        None => cmd.env_remove("RUST_LOG"),
    };
    if with_level {
        cmd.env("WITH_LEVEL", "1");
    }
    let out = cmd.output().unwrap();
    assert!(out.status.success(), "{}", text(&out));
    String::from_utf8_lossy(&out.stderr)
        .lines()
        .filter(|l| l.starts_with('[') || l.starts_with("warning: invalid logging"))
        .map(|l| match l.split_once(' ') {
            Some((_, rest)) if l.starts_with('[') => rest.to_string(),
            _ => l.to_string(),
        })
        .collect()
}

/// Builds `logs.wj`, the copy of the program whose name the binary gets. `None` without a crate registry.
fn compile(dir: &Path) -> Option<std::path::PathBuf> {
    std::fs::copy(dir.join("main.wj"), dir.join("logs.wj")).unwrap();
    let build = Command::new(WJ)
        .args(["build", "logs.wj", "--output", "out"])
        .current_dir(dir)
        .output()
        .unwrap();
    if !build.status.success() && skipped_without_registry(&text(&build)) {
        return None;
    }
    assert!(build.status.success(), "{}", text(&build));
    let target = dir.join("target");
    let cargo = Command::new("cargo")
        .args(["build", "--quiet", "--target-dir"])
        .arg(&target)
        .current_dir(dir.join("out"))
        .output()
        .unwrap();
    assert!(cargo.status.success(), "{}", text(&cargo));
    let name = format!("logs{}", std::env::consts::EXE_SUFFIX);
    Some(target.join("debug").join(name))
}

/// The messages are cargo's own, each recorded from a real run.
#[test]
fn only_an_unreachable_registry_skips_a_compiled_comparison() {
    let offline =
        "note: offline mode (via `--offline`) can sometimes cause surprising resolution failures";
    let no_crate =
        "error: no matching package named `anyhow` found\nlocation searched: crates.io index";
    let no_version = "error: failed to select a version for the requirement `anyhow = \"^99\"`";
    let download =
        "error: failed to download from `https://static.crates.io/crates/anyhow/1.0.105/download`";
    let index = "Caused by:\n  unable to update registry `crates-io`";
    for unreachable in [download, index, &format!("{no_crate}\n{offline}")] {
        assert!(registry_unreachable(unreachable), "{unreachable}");
    }
    let rustc = "error[E0308]: mismatched types\nerror: could not compile `logs` (bin \"logs\")";
    for broken in [
        no_crate,
        no_version,
        &format!("{no_version}\n{offline}"),
        rustc,
    ] {
        assert!(!registry_unreachable(broken), "{broken}");
    }
}

#[test]
fn rust_log_means_what_env_logger_makes_of_it() {
    let values = [
        None,
        Some(""),
        Some("warn"),
        Some("WARN"),
        // no level of env_logger: the name of a module that writes nothing
        Some("warning"),
        Some("off"),
        Some("windjammer_runtime=debug"),
        Some("other=trace"),
        Some("warn,windjammer_runtime::log_mod=trace"),
        Some("info/^w"),
        Some("loud=3"),
    ];
    let dir = project(LOGS);
    let Some(program) = compile(dir.path()) else {
        return;
    };
    for with_level in [false, true] {
        for value in values {
            let mut interpreted = Command::new(WJ);
            interpreted
                .args(["run", "--interpret", "--caps", "off", "main.wj"])
                .current_dir(dir.path());
            let want = logged(Command::new(&program), value, with_level);
            let got = logged(interpreted, value, with_level);
            assert_eq!(got, want, "RUST_LOG={value:?}, with_level={with_level}");
        }
    }
}

const WORDS: &str = r#"
use std::mime
use std::time

fn main() {
    for ext in ["html", "htm", "HTML", ".js", "mjs", " json ", "jpeg", "ico", "woff2", "ts", "map", "html5", "md", "rs", "nope", ""] {
        println("${ext}: ${mime.from_extension(ext)}")
    }
    for path in ["a/index.HTM", "b.tar.gz", "c.map", "noext", ".js"] {
        println("${path}: ${mime.from_path(path)}")
    }
    for text in ["1d2h3m4s5ms", "2H", "10MS", "7", "5min", "3 s", "4x", "s", "1h30", ""] {
        match time.parse_duration_ms(text) {
            Ok(ms) => println("${text}: ${ms}"),
            Err(e) => println("${text}: ${e}"),
        }
    }
}
"#;

#[test]
fn extensions_and_duration_units_are_read_alike_in_both_engines() {
    let (interpreted, ok) = run("--interpret", WORDS, &[]);
    assert!(ok, "{interpreted}");
    let (compiled, ok) = run("--compiled", WORDS, &[]);
    if !ok && skipped_without_registry(&compiled) {
        return;
    }
    assert!(ok, "{compiled}");
    let program_output = |all: &str| -> Vec<String> {
        all.lines()
            .filter(|l| l.contains(": ") && !l.starts_with("wj"))
            .map(str::to_string)
            .collect()
    };
    let got = program_output(&interpreted);
    assert_eq!(got, program_output(&compiled));
    for line in [
        "html: text/html; charset=utf-8",
        "nope: application/octet-stream",
        "5min: unknown duration unit",
    ] {
        assert!(got.iter().any(|l| l == line), "{line} in {got:?}");
    }
}

#[test]
fn an_unknown_configuration_format_is_refused_by_its_name() {
    // the texts of `windjammer_runtime::config`
    let source = r#"
use std::config

fn show(text: string, format: string) {
    match config.to_json(text, format) {
        Ok(json) => println(json),
        Err(e) => println(e),
    }
}

fn main() {
    show("a = 1", " TOML ")
    show("a: 1", "yml")
    show("", "yml")
    show("a = 1", " Ini ")
}
"#;
    let (out, ok) = run("--interpret", source, &[]);
    assert!(ok, "{out}");
    let lines: Vec<&str> = out.lines().take(4).collect();
    assert_eq!(
        lines,
        [
            r#"{"a":1}"#,
            r#"{"a":1}"#,
            "empty yaml",
            "unknown config format: ini"
        ]
    );
}

#[test]
fn an_extension_method_of_http_has_no_route_and_no_name() {
    let source = r#"
use std::http::*

fn any(req: Request) -> ServerResponse {
    ServerResponse::ok(req.path())
}

fn main() {
    println(HttpMethod::from_str("PROPFIND").is_none())
    match HttpMethod::from_str("delete") {
        Some(m) => println("x" + m),
        None => println("none"),
    }
    let _ = http::serve("127.0.0.1:1", Router::new().get("/a", any).post("/b", any))
}
"#;
    let dir = project(source);
    let requests = r#"[
 {"request": {"method": "head", "path": "/a"}},
 {"request": {"method": "HEAD", "path": "/b"}},
 {"request": {"method": "PROPFIND", "path": "/a"}},
 {"request": {"method": "POST", "path": "/b"}}
]"#;
    std::fs::write(dir.path().join("mock.json"), requests).unwrap();
    let out = Command::new(WJ)
        .args([
            "run",
            "--interpret",
            "--no-lint",
            "--mock-http",
            "mock.json",
            "main.wj",
        ])
        .current_dir(dir.path())
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out));
    assert_eq!(String::from_utf8_lossy(&out.stdout), "true\nxDELETE\n");
    let stderr = String::from_utf8_lossy(&out.stderr);
    let answers: Vec<&str> = stderr
        .lines()
        .filter(|l| l.starts_with("[mock-http]"))
        .map(str::trim_end)
        .collect();
    assert_eq!(
        answers,
        [
            "[mock-http] HEAD /a -> 200 /a",
            "[mock-http] HEAD /b -> 405",
            "[mock-http] PROPFIND /a -> 405",
            "[mock-http] POST /b -> 200 /b"
        ]
    );
}

#[test]
fn every_format_type_renders_alike_and_an_unknown_one_is_refused() {
    let source = r##"
fn main() {
    let n = 254
    let f = 1234.5
    println("${n:x}|${n:#X}|${n:010b}|${n:o}|${n:?}|${n:e}|${f:E}|${f:+.1}|${n:>6x}|${f:?}|${n:#06x}")
}
"##;
    let line = |engine: &str| {
        let (out, ok) = run(engine, source, &[]);
        assert!(ok, "{out}");
        out.lines()
            .find(|l| l.contains('|'))
            .unwrap_or_default()
            .to_string()
    };
    assert_eq!(line("--interpret"), line("--compiled"));
    // rustc refuses all three too: no such type, and `#` stands before the width
    for unknown in ["hex", "xx", "5#?"] {
        let source = format!("fn main() {{\n    println(format(\"{{:{unknown}}}\", 7))\n}}\n");
        let (out, ok) = run("--interpret", &source, &[]);
        let word = unknown.trim_start_matches('5');
        assert!(
            !ok && out.contains(&format!("unknown format trait `{word}` (known: `?`, `x`")),
            "{out}"
        );
    }
}
