//! The agent-loop tool surface: check / run / test / format / explain / docs-search (check, run, test and explain also take a `path`), each with a JSON schema
//! and behavior equal to the CLI. `run_code` and `test_code` spawn `wj`; set `WJ_BIN` or build it first
//! (`cargo build --bin wj`): the tests fail with instructions when it cannot be found.

use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::Mutex;
use windjammer_lsp::database::WindjammerDatabase;
use windjammer_mcp::protocol::ToolContent;
use windjammer_mcp::tools::ToolRegistry;

fn locate_wj() {
    if std::env::var("WJ_BIN").is_ok() {
        return;
    }
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let mut candidates = vec![];
    if let Ok(t) = std::env::var("CARGO_TARGET_DIR") {
        candidates.push(PathBuf::from(&t).join("debug/wj"));
        candidates.push(PathBuf::from(&t).join("release/wj"));
    }
    candidates.push(manifest.join("../../target/debug/wj"));
    candidates.push(manifest.join("../../target/release/wj"));
    for c in candidates {
        if c.exists() {
            std::env::set_var("WJ_BIN", c);
            return;
        }
    }
    panic!("wj binary not found: run `cargo build --bin wj` or set WJ_BIN");
}

/// One working root for the whole test binary (tests run in parallel and share the environment).
fn root() -> &'static PathBuf {
    static ROOT: std::sync::OnceLock<(tempfile::TempDir, PathBuf)> = std::sync::OnceLock::new();
    &ROOT
        .get_or_init(|| {
            let dir = tempfile::tempdir().unwrap();
            // The root is a subdirectory, so its parent exists and `..` paths reach the containment check.
            let root = dir.path().canonicalize().unwrap().join("root");
            std::fs::create_dir_all(&root).unwrap();
            std::env::set_var("WJ_MCP_ROOT", &root);
            (dir, root)
        })
        .1
}

fn registry() -> ToolRegistry {
    locate_wj();
    root();
    ToolRegistry::new(Arc::new(Mutex::new(WindjammerDatabase::new())))
}

async fn call(name: &str, args: serde_json::Value) -> (bool, serde_json::Value) {
    let r = registry().call_tool(name, args).await.expect("tool call");
    let text = match &r.content[0] {
        ToolContent::Text { text } => text.clone(),
        _ => panic!("expected text content"),
    };
    (r.is_error, serde_json::from_str(&text).unwrap_or_else(|_| panic!("not JSON: {}", text)))
}

#[test]
fn agent_loop_tools_have_json_schemas() {
    let tools = tokio::runtime::Runtime::new().unwrap().block_on(async { registry().list_tools() });
    for name in ["check_code", "run_code", "test_code", "explain_error"] {
        let t = tools.iter().find(|t| t.name == name).unwrap_or_else(|| panic!("tool {} missing", name));
        let props = t.input_schema["properties"].as_object().unwrap_or_else(|| panic!("{} has no properties", name));
        assert!(props.contains_key("path"), "{} must accept a `path`", name);
    }
    for (name, required) in [
        ("format_code", "code"),
        ("docs_search", "query"),
        ("explain_error", "error"),
    ] {
        let t = tools.iter().find(|t| t.name == name).unwrap_or_else(|| panic!("tool {} missing", name));
        assert!(!t.description.is_empty());
        let req = t.input_schema["required"].as_array().unwrap_or_else(|| panic!("{} schema has no required list", name));
        assert!(req.iter().any(|r| r == required), "{} must require `{}`", name, required);
        assert_eq!(t.input_schema["type"], "object");
    }
}

#[tokio::test]
async fn check_code_accepts_good_and_reports_lint_with_span() {
    let (err, v) = call("check_code", serde_json::json!({"code": "fn main() {\n    println(\"hi\")\n}\n"})).await;
    assert!(!err);
    assert_eq!(v["success"], true);

    let src = "fn main() {\n    let v = [1, 2]\n    let n = v.iter().count()\n    println(\"${n}\")\n}\n";
    let (err, v) = call("check_code", serde_json::json!({"code": src})).await;
    assert!(err, "errors must set is_error");
    assert_eq!(v["success"], false);
    // the shape is docs/diagnostics-schema.json (schema_version 2), the same report `wj check --json` prints
    let d = &v["diagnostics"][0];
    assert_eq!(d["code"], "W0003");
    assert_eq!(d["primary_span"]["line_start"], 3, "{}", v);
    assert_eq!(d["primary_span"]["file"], "main.wj", "spans must not leak scratch paths");
    assert_eq!(d["fixes"][0]["edits"][0]["file"], "main.wj", "fix edits must not leak scratch paths: {}", v);
}

#[tokio::test]
async fn check_code_reports_parse_errors() {
    let (err, v) = call("check_code", serde_json::json!({"code": "fn main() { let x = }"})).await;
    assert!(err);
    let d = &v["diagnostics"][0];
    assert_eq!(d["code"], "WJ0011", "syntax errors are WJ0011: {}", v);
    assert_eq!(d["category"], "syntax");
    assert_eq!(d["primary_span"]["line_start"], 1);
    assert_eq!(d["primary_span"]["file"], "main.wj");
}

#[tokio::test]
async fn run_code_captures_stdout_and_exit_codes() {
    let (err, v) = call("run_code", serde_json::json!({"code": "fn main() {\n    println(\"${6 * 7}\")\n}\n"})).await;
    assert!(!err);
    assert_eq!(v["stdout"], "42\n");
    assert_eq!(v["exit_code"], 0);

    let (err, v) = call("run_code", serde_json::json!({"code": "fn main() {\n    println(\"x\")\n    panic(\"boom\")\n}\n"})).await;
    assert!(err);
    assert_eq!(v["exit_code"], 101);
    assert_eq!(v["stdout"], "x\n");
    assert!(v["stderr"].as_str().unwrap().contains("boom"));
}

#[tokio::test]
async fn run_code_enforces_timeout() {
    let src = "fn main() {\n    let mut i = 0\n    loop { i += 1 }\n}\n";
    let (err, v) = call("run_code", serde_json::json!({"code": src, "timeout_secs": 1})).await;
    assert!(err);
    assert_eq!(v["timed_out"], true);
}

#[tokio::test]
async fn test_code_reports_pass_and_fail() {
    let pass = "@test\nfn ok() {\n    assert_eq(1 + 1, 2)\n}\n";
    let (err, v) = call("test_code", serde_json::json!({"code": pass})).await;
    assert!(!err, "{}", v);
    assert_eq!(v["passed"], true);
    assert!(v["summary"].as_str().unwrap().contains("1 passed; 0 failed"));

    let fail = "@test\nfn bad() {\n    assert_eq(1 + 1, 3)\n}\n";
    let (err, v) = call("test_code", serde_json::json!({"code": fail})).await;
    assert!(err);
    assert_eq!(v["passed"], false);
    assert!(v["summary"].as_str().unwrap().contains("1 failed"));
}

#[tokio::test]
async fn format_code_is_idempotent_and_reports_errors() {
    let messy = "fn main(){\nprintln(\"x\")\n}\n";
    let (_, v) = call("format_code", serde_json::json!({"code": messy})).await;
    let once = v["formatted"].as_str().unwrap().to_string();
    assert!(once.contains("fn main() {"));
    let (_, v2) = call("format_code", serde_json::json!({"code": once})).await;
    assert_eq!(v2["changed"], false, "formatting must be idempotent");
}

#[tokio::test]
async fn docs_search_finds_apis_and_ranks_exact_names_first() {
    let (_, v) = call("docs_search", serde_json::json!({"query": "sort_by_key", "limit": 3})).await;
    assert!(v["count"].as_u64().unwrap() >= 1);
    assert_eq!(v["results"][0]["name"], "sort_by_key");
    let (_, v) = call("docs_search", serde_json::json!({"query": "zzz-nothing"})).await;
    assert_eq!(v["count"], 0);
}

#[tokio::test]
async fn explain_error_covers_catalog_codes() {
    let (err, v) = call("explain_error", serde_json::json!({"error": "error WJ0001: cannot find value"})).await;
    assert!(!err);
    assert_eq!(v["success"], true);
    assert!(!v["explanation"].as_str().unwrap().is_empty());
}

#[tokio::test]
async fn invalid_arguments_are_rejected() {
    let r = registry().call_tool("check_code", serde_json::json!({"nope": 1})).await;
    assert!(r.is_err(), "missing `code` and `path` must be a validation error");
}

#[test]
fn removed_template_generators_are_gone() {
    let names: Vec<String> = tokio::runtime::Runtime::new()
        .unwrap()
        .block_on(async { registry().list_tools() })
        .into_iter()
        .map(|t| t.name)
        .collect();
    for gone in ["generate_code", "generate_component", "generate_game_entity", "analyze_ssr_routing"] {
        assert!(!names.iter().any(|n| n == gone), "{} must not be registered", gone);
    }
}

fn write_project(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = root().join(name);
    for (rel, text) in files {
        let f = dir.join(rel);
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, text).unwrap();
    }
    dir
}

#[tokio::test]
async fn check_code_accepts_a_relative_file_and_a_project_directory() {
    write_project("chk", &[("main.wj", "fn main() {\n    println(\"hi\")\n}\n")]);
    let (err, v) = call("check_code", serde_json::json!({"path": "chk/main.wj"})).await;
    assert!(!err, "{}", v);
    assert_eq!(v["success"], true);
    let (err, v) = call("check_code", serde_json::json!({"path": "chk"})).await;
    assert!(!err, "{}", v);
    assert_eq!(v["success"], true);
}

#[tokio::test]
async fn run_and_test_accept_paths() {
    write_project(
        "runproj",
        &[("main.wj", "fn main() {\n    println(\"${6 * 7}\")\n}\n")],
    );
    let (err, v) = call("run_code", serde_json::json!({"path": "runproj/main.wj"})).await;
    assert!(!err, "{}", v);
    assert_eq!(v["stdout"], "42\n");

    write_project(
        "testproj",
        &[("suite_test.wj", "@test\nfn ok() {\n    assert_eq(1 + 1, 2)\n}\n")],
    );
    let (err, v) = call("test_code", serde_json::json!({"path": "testproj/suite_test.wj"})).await;
    assert!(!err, "{}", v);
    assert_eq!(v["passed"], true);
}

#[tokio::test]
async fn explain_error_reads_context_from_a_path() {
    write_project("ctx", &[("a.wj", "fn main() {}\n")]);
    let (err, v) = call(
        "explain_error",
        serde_json::json!({"error": "error WJ0001: cannot find value", "path": "ctx/a.wj"}),
    )
    .await;
    assert!(!err);
    assert_eq!(v["success"], true);
}

#[tokio::test]
async fn path_tools_refuse_dotdot_and_outside_paths() {
    // `../outside.wj` and `chk/../../outside.wj` exist (next to the root), so they fail on containment, not on a missing file.
    let f = root().parent().unwrap().join("outside.wj");
    std::fs::write(&f, "fn main() {}\n").unwrap();
    std::fs::create_dir_all(root().join("chk")).unwrap();
    let abs = f.to_str().unwrap().to_string();
    for tool in ["check_code", "run_code", "test_code"] {
        for bad in ["..", "../outside.wj", "chk/../../outside.wj", abs.as_str()] {
            let r = registry().call_tool(tool, serde_json::json!({ "path": bad })).await;
            assert!(r.is_err(), "{} must refuse path {:?}", tool, bad);
        }
    }
    let r = registry()
        .call_tool("explain_error", serde_json::json!({"error": "e", "path": abs}))
        .await;
    assert!(r.is_err(), "explain_error must refuse an outside path");
}

#[cfg(unix)]
#[tokio::test]
async fn path_tools_refuse_symlinks_that_escape_the_root() {
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("x.wj"), "fn main() {}\n").unwrap();
    let link = root().join("escape_link");
    let _ = std::fs::remove_file(&link);
    std::os::unix::fs::symlink(outside.path(), &link).unwrap();
    for tool in ["check_code", "run_code", "test_code"] {
        for bad in ["escape_link", "escape_link/x.wj"] {
            let r = registry().call_tool(tool, serde_json::json!({ "path": bad })).await;
            assert!(r.is_err(), "{} must refuse symlinked path {:?}", tool, bad);
        }
    }
}

#[tokio::test]
async fn code_and_path_together_or_neither_are_rejected() {
    write_project("both", &[("main.wj", "fn main() {}\n")]);
    for tool in ["check_code", "run_code", "test_code"] {
        let r = registry()
            .call_tool(tool, serde_json::json!({"code": "fn main() {}", "path": "both/main.wj"}))
            .await;
        assert!(r.is_err(), "{} with both", tool);
        let r = registry().call_tool(tool, serde_json::json!({})).await;
        assert!(r.is_err(), "{} with neither", tool);
    }
}
