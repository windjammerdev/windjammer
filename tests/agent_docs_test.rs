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

//! Agent docs cannot rot: every fenced code block under `docs/agent/` is extracted and executed.
//!
//! * ```` ```windjammer ````       a program: `wj run --interpret`, stdout must equal its `// expect:` lines
//! * ```` ```windjammer,test ````  a test file: `wj test --interpret` must pass
//! * ```` ```windjammer,bad ````   a "what not to write" block: `wj check --json` must report a diagnostic
//! * ```` ```windjammer,parse ```` a fragment: wrapped in `fn main() { .. }` and only parsed (`wj check`)
//!
//! The info string is a comma-separated annotation list shared with docs-truth (`tools/docs_truth/fences.rs`),
//! so `windjammer,should_fail,bad` is a `bad` block here: the kind is the first annotation this file knows.
//!
//! Also: the main context pack stays within its token budget, the `wj docs` CLI answers real queries
//! from the embedded index, and the agent-tool instruction files agree with the CLI.

#[path = "common/rel_key.rs"]
mod rel_key;
use rel_key::rel_key;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use tempfile::TempDir;

const WJ: &str = env!("CARGO_BIN_EXE_wj");

fn docs_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/agent")
}

#[derive(Debug)]
struct Block {
    file: String,
    line: usize,
    kind: String,
    code: String,
}

fn md_files(dir: &Path, out: &mut Vec<PathBuf>) {
    if let Ok(rd) = fs::read_dir(dir) {
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                md_files(&p, out);
            } else if p.extension().and_then(|x| x.to_str()) == Some("md") || p.extension().and_then(|x| x.to_str()) == Some("mdc") {
                out.push(p);
            }
        }
    }
}

fn extract(text: &str, file: &str) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut cur: Option<(String, usize, Vec<&str>)> = None;
    for (i, l) in text.lines().enumerate() {
        if let Some(rest) = l.strip_prefix("```") {
            match cur.take() {
                Some((kind, line, code)) => {
                    if kind == "windjammer" || kind.starts_with("windjammer,") || kind == "wj" || kind.starts_with("wj,") {
                        blocks.push(Block { file: file.to_string(), line, kind, code: code.join("\n") + "\n" });
                    }
                }
                None => cur = Some((rest.trim().to_string(), i + 1, Vec::new())),
            }
        } else if let Some((_, _, code)) = cur.as_mut() {
            code.push(l);
        }
    }
    blocks
}

/// The pilot-8 candidate sheets (`bench/agent-dx/packs/pilot8/`): their idiom block is code an agent copies, so it runs here too.
fn pilot8_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("bench/agent-dx/packs/pilot8")
}

fn all_blocks() -> Vec<Block> {
    let mut files = Vec::new();
    md_files(&docs_dir(), &mut files);
    md_files(&pilot8_dir(), &mut files);
    files.sort();
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    files
        .iter()
        .flat_map(|f| extract(&fs::read_to_string(f).unwrap(), &rel_key(f.strip_prefix(root).unwrap())))
        .collect()
}

fn expect_lines(code: &str) -> Vec<String> {
    code.lines()
        .filter_map(|l| l.strip_prefix("// expect:").map(|r| r.strip_prefix(' ').unwrap_or(r).to_string()))
        .collect()
}

fn check_block(b: &Block) -> Option<String> {
    let d = TempDir::new().unwrap();
    let who = format!("{}:{}", b.file, b.line);
    match b.kind.split(',').skip(1).find(|a| matches!(*a, "bad" | "parse" | "test")).unwrap_or("run") {
        "bad" => {
            let f = d.path().join("bad.wj");
            fs::write(&f, &b.code).unwrap();
            let o = Command::new(WJ).args(["check", "--json"]).arg(&f).output().unwrap();
            let v: serde_json::Value = match serde_json::from_slice(&o.stdout) {
                Ok(v) => v,
                Err(e) => return Some(format!("{}: check printed invalid JSON: {}", who, e)),
            };
            if v["diagnostics"].as_array().map(|a| a.is_empty()).unwrap_or(true) {
                return Some(format!("{}: a `bad` block produced no diagnostic: {}", who, v));
            }
            None
        }
        "parse" => {
            let f = d.path().join("frag.wj");
            fs::write(&f, format!("fn main() {{\n{}}}\n", b.code)).unwrap();
            let o = Command::new(WJ).args(["check", "--json"]).arg(&f).output().unwrap();
            let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap_or_default();
            if v["success"] != true {
                return Some(format!("{}: fragment does not check: {}", who, v));
            }
            None
        }
        "test" => {
            let f = d.path().join("doc_test.wj");
            fs::write(&f, &b.code).unwrap();
            let o = Command::new(WJ).args(["test", "--interpret"]).arg(&f).output().unwrap();
            if o.status.success() {
                None
            } else {
                Some(format!("{}: tests failed:\n{}", who, String::from_utf8_lossy(&o.stdout)))
            }
        }
        _ => {
            let f = d.path().join("doc.wj");
            fs::write(&f, &b.code).unwrap();
            let want = expect_lines(&b.code);
            if want.is_empty() {
                return Some(format!("{}: program block has no `// expect:` line", who));
            }
            let o = Command::new(WJ).args(["run", "--interpret"]).arg(&f).output().unwrap();
            let got: Vec<String> = String::from_utf8_lossy(&o.stdout).lines().map(String::from).collect();
            if got != want || !o.status.success() {
                Some(format!("{}: expected {:?}, got {:?} ({})", who, want, got, String::from_utf8_lossy(&o.stderr).lines().next().unwrap_or("")))
            } else {
                None
            }
        }
    }
}

#[test]
fn every_code_block_in_agent_docs_is_checked() {
    let blocks = all_blocks();
    assert!(blocks.len() >= 25, "expected many checked blocks, found {}", blocks.len());
    assert!(blocks.iter().any(|b| b.kind.ends_with(",bad")), "the guide must show what NOT to write");
    assert!(blocks.iter().any(|b| b.kind.ends_with(",test")), "the guide must show a test");
    let failures: Vec<String> = blocks.iter().filter_map(check_block).collect();
    assert!(failures.is_empty(), "{} of {} blocks failed:\n{}", failures.len(), blocks.len(), failures.join("\n"));
}

#[test]
fn doc_block_checker_detects_a_wrong_expectation() {
    let wrong = Block {
        file: "synthetic".into(),
        line: 1,
        kind: "windjammer".into(),
        code: "// expect: 4\nfn main() { println(\"${2 + 3}\") }\n".into(),
    };
    assert!(check_block(&wrong).is_some(), "a block whose expect line is wrong must fail");
    let clean_bad = Block {
        file: "synthetic".into(),
        line: 1,
        kind: "windjammer,bad".into(),
        code: "fn main() { println(\"ok\") }\n".into(),
    };
    assert!(check_block(&clean_bad).is_some(), "a `bad` block that is actually fine must fail");
}

/// The default agent sheet is a ratchet: lower this number when the sheet shrinks, never raise it without a measurement
/// (bench/agent-dx pilot 3: a 1.5 KB sheet matched the 15 KB pack at a third fewer input tokens).
const SHEET_BUDGET_BYTES: usize = 2_048;
/// The full reference behind the sheet (searchable with `wj docs`): about 6k tokens at 3.2 chars/token.
const REFERENCE_BUDGET_BYTES: usize = 19_200;

#[test]
fn default_sheet_fits_its_ratchet_and_points_at_the_tools() {
    let text = fs::read_to_string(docs_dir().join("WINDJAMMER_FOR_AGENTS.md")).unwrap();
    assert!(text.len() <= SHEET_BUDGET_BYTES, "WINDJAMMER_FOR_AGENTS.md is {} bytes; ratchet is {}", text.len(), SHEET_BUDGET_BYTES);
    for needle in ["wj docs", "wj explain", "wj build", "wj check", "wj run --interpret", "wj run --compiled", "must succeed", "as int", "/dev/stdin", "${x:?}", "one command, `wj run --verify FILE`", "wj verify: OK"] {
        assert!(text.contains(needle), "default sheet must mention `{}`", needle);
    }
    assert!(!extract(&text, "sheet").is_empty(), "the sheet carries an executed example");
}

/// Shrink-only token budgets of the pilot-8 candidate sheets (bytes; 3.2 bytes per token). The pilot-7 sheets they extend are
/// 1683 (U) and 1955 (V3) bytes; the idiom block (split+collect, exit status, trait objects, recursive enums, owned
/// text, mutating through `self`) replaces the sheet's old example and adds 905 bytes (about 283 tokens), and the output line (agent mode: stderr included, `exit status: N`) 157 more (about 49). Lower these
/// when the block shrinks; raise one only with a measurement (PILOT8_SHEET_AB.md).
const PILOT8_BUDGET_BYTES: [(&str, usize); 3] = [("sheet_u8.md", 3_700), ("sheet_u8s.md", 3_740), ("sheet_v4.md", 4_130)];

#[test]
fn pilot8_sheets_are_executed_budgeted_and_state_the_verify_rule() {
    let all = all_blocks();
    for (name, budget) in PILOT8_BUDGET_BYTES {
        let text = fs::read_to_string(pilot8_dir().join(name)).unwrap();
        assert!(text.len() <= budget, "{name} is {} bytes; ratchet is {budget}", text.len());
        assert!(all.iter().any(|b| b.file.ends_with(name) && b.kind == "windjammer"), "{name} carries an executed idiom block");
        for needle in ["Box<E>", "Box<dyn Sh>", "process::exit", ".collect()", ".to_string()", "let mut", "exit status: N", "no redirects, no chains", "--stdin-file", "space followed by `=`"] {
            assert!(text.contains(needle), "{name} must show `{needle}`");
        }
        assert!(!text.contains("until it exits 0"), "{name}: `--verify` exits 0 for a program that exits 1 on purpose, so \"until it exits 0\" is wrong");
    }
    let v4 = fs::read_to_string(pilot8_dir().join("sheet_v4.md")).unwrap();
    assert!(v4.contains("wj verify: OK") && v4.contains("exits 0 when both runs agree"), "the verify sheet names the OK line");
    // the sharper opening is the only difference between U8 and U8s
    let (u8a, u8s) = (fs::read_to_string(pilot8_dir().join("sheet_u8.md")).unwrap(), fs::read_to_string(pilot8_dir().join("sheet_u8s.md")).unwrap());
    let rest = |t: &str| t.lines().skip(3).collect::<Vec<_>>().join("\n");
    assert_eq!(rest(&u8a), rest(&u8s), "U8 and U8s differ only in the opening paragraph");
}

/// Shell shapes an agent harness refuses (`Bash(wj run:*)` allow-lists match one plain command): none may appear in an
/// example command of any agent sheet, so the sheets never teach them. The one sentence that names them to forbid them
/// is the line that starts with "One command, no redirects".
const DENIED_SHAPES: [&str; 12] = ["2>&1", "&&", "||", "$?", "${PIPESTATUS", " | ", "; ", " > ", " < ", "$(", "<<", "./build"];

fn denied_shape_in(text: &str) -> Option<String> {
    for l in text.lines().filter(|l| !l.contains("no redirects, no chains") && !l.starts_with("- Input:")) {
        // examples: shell-looking inline code and shell fences (the program fences are Windjammer, where `||` and `&&` are operators)
        let mut rest = l;
        while let Some(i) = rest.find('`') {
            let Some(j) = rest[i + 1..].find('`') else { break };
            let code = &rest[i + 1..i + 1 + j];
            if code.starts_with("wj ") || code.starts_with("printf ") || code.starts_with("./") {
                if let Some(s) = DENIED_SHAPES.iter().find(|s| code.contains(**s)) {
                    return Some(format!("`{code}` contains {s}"));
                }
                // the Bash safety check refuses a space followed by `=` and a non-space, quoted or not (measured, pilot 8)
                let b = code.as_bytes();
                if b.windows(3).any(|w| w[0] == b' ' && w[1] == b'=' && !w[2].is_ascii_whitespace()) {
                    return Some(format!("`{code}` has a space followed by `=`"));
                }
            }
            rest = &rest[i + j + 2..];
        }
    }
    None
}

#[test]
fn agent_sheets_teach_no_denied_shell_shape() {
    let mut files = vec![docs_dir().join("WINDJAMMER_FOR_AGENTS.md")];
    for (name, _) in PILOT8_BUDGET_BYTES {
        files.push(pilot8_dir().join(name));
    }
    files.push(Path::new(env!("CARGO_MANIFEST_DIR")).join("bench/agent-dx/packs/pilot7/sheet_u.md"));
    for f in files {
        let t = fs::read_to_string(&f).unwrap();
        assert_eq!(denied_shape_in(&t), None, "{}", f.display());
    }
    // the detector is not vacuous
    assert!(denied_shape_in("- run `wj run --verify m.wj 2>&1 | head`").is_some());
    assert!(denied_shape_in("- run `wj build m.wj && ./m`").is_some());
    assert!(denied_shape_in("- run `wj run --verify m.wj`").is_none());
    assert!(denied_shape_in("- run `wj run --verify --stdin-file in.txt m.wj`").is_none());
    assert!(denied_shape_in("- then `./build/main`").is_some());
    assert!(denied_shape_in("- `printf 'set A2 =A1*3' > in.txt`").is_some(), "space then = then non-space");
    assert!(denied_shape_in("- `wj run --verify m.wj 'a =SUM(b)'`").is_some());
    assert!(denied_shape_in("- `wj run m.wj 'A2=A1*3'`").is_none(), "no space before =");
    assert!(denied_shape_in("- `wj run m.wj 'x = y'`").is_none(), "a space after = is allowed");
    assert!(denied_shape_in("- `printf 'a' | wj run m.wj`").is_some());
}

#[test]
fn default_sheet_has_no_benchmark_task_hints() {
    // Guardrail from docs/design/agent-preference.md: the sheet teaches the language, never the benchmark.
    let sheet = fs::read_to_string(docs_dir().join("WINDJAMMER_FOR_AGENTS.md")).unwrap().to_lowercase();
    let reference = fs::read_to_string(docs_dir().join("WINDJAMMER_REFERENCE.md")).unwrap().to_lowercase();
    let tasks = Path::new(env!("CARGO_MANIFEST_DIR")).join("bench/agent-dx/tasks");
    for e in fs::read_dir(tasks).unwrap().flatten() {
        let id = e.file_name().to_string_lossy().to_lowercase();
        let meta = fs::read_to_string(e.path().join("task.json")).unwrap_or_default();
        let title = meta.split("\"title\"").nth(1).and_then(|t| t.split('"').nth(1)).unwrap_or("").to_lowercase();
        for (name, doc) in [("sheet", &sheet), ("reference", &reference)] {
            assert!(!doc.contains(&id), "{} mentions benchmark task id {}", name, id);
            assert!(title.len() < 8 || !doc.contains(&title), "{} mentions benchmark task title `{}`", name, title);
        }
    }
}

#[test]
fn full_reference_keeps_its_budget_and_core_material() {
    let text = fs::read_to_string(docs_dir().join("WINDJAMMER_REFERENCE.md")).unwrap();
    assert!(text.len() <= REFERENCE_BUDGET_BYTES, "WINDJAMMER_REFERENCE.md is {} bytes; budget is {}", text.len(), REFERENCE_BUDGET_BYTES);
    for needle in ["wj check --json", "wj run --interpret", "wj test --interpret", "wj build", "ADR-0014", "ADR-0015"] {
        assert!(text.contains(needle), "reference must mention `{}`", needle);
    }
}

#[test]
fn cheat_sheets_exist_and_are_checked() {
    for name in ["cheatsheet_from_rust.md", "cheatsheet_from_python.md", "cheatsheet_from_go.md", "cheatsheet_from_typescript.md"] {
        let text = fs::read_to_string(docs_dir().join(name)).unwrap_or_else(|_| panic!("missing {}", name));
        let n = extract(&text, name).len();
        assert!(n >= 4, "{} needs >= 4 checked examples, has {}", name, n);
        assert!(text.contains("| "), "{} must contain mapping tables", name);
    }
}

#[test]
fn wj_docs_answers_queries_offline() {
    let run = |q: &[&str]| {
        let mut args = vec!["docs"];
        args.extend_from_slice(q);
        let o = Command::new(WJ).args(&args).output().unwrap();
        assert!(o.status.success());
        String::from_utf8_lossy(&o.stdout).to_string()
    };
    assert!(run(&["hashmap", "entry"]).contains("entry"), "HashMap entry must be findable");
    assert!(run(&["sort_by_key"]).contains("sort_by_key"));
    assert!(run(&["pipe"]).to_lowercase().contains("pipe"));
    assert!(run(&["unwrap"]).contains("unwrap_or"), "agents searching unwrap must be pointed at alternatives");
    assert!(run(&["compiled", "path", "gaps"]).contains("WINDJAMMER_REFERENCE"), "the full reference must stay reachable through `wj docs`");
    assert!(run(&["zzzz-no-such-thing"]).contains("no matches"));
    let json = run(&["--json", "fold"]);
    let v: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert!(v.as_array().map(|a| !a.is_empty()).unwrap_or(false));
}

#[test]
fn wj_check_json_reports_diagnostics_with_spans() {
    let d = TempDir::new().unwrap();
    let f = d.path().join("lint.wj");
    fs::write(&f, "fn main() {\n    let v = [1, 2]\n    let n = v.iter().count()\n    println(\"${n}\")\n}\n").unwrap();
    let o = Command::new(WJ).args(["check", "--json"]).arg(&f).output().unwrap();
    assert_eq!(o.status.code(), Some(1), "an error diagnostic must exit 1");
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["success"], false);
    let diag = &v["diagnostics"][0];
    assert_eq!(diag["code"], "W0003");
    assert_eq!(diag["primary_span"]["line_start"], 3);
    assert!(diag["help"][0].as_str().unwrap().contains("iter"));

    let ok = d.path().join("ok.wj");
    fs::write(&ok, "fn main() {\n    println(\"hi\")\n}\n").unwrap();
    let o = Command::new(WJ).args(["check", "--json"]).arg(&ok).output().unwrap();
    assert!(o.status.success());
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["success"], true);
    assert_eq!(v["diagnostics"].as_array().unwrap().len(), 0);

    let bad = d.path().join("bad.wj");
    fs::write(&bad, "fn main() { let x = }\n").unwrap();
    let o = Command::new(WJ).args(["check", "--json"]).arg(&bad).output().unwrap();
    assert_eq!(o.status.code(), Some(1));
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["diagnostics"][0]["code"], "WJ0011", "syntax errors are WJ0011 (docs/diagnostics-schema.json)");
}

#[test]
fn skill_and_templates_describe_the_real_loop() {
    let skill = fs::read_to_string(docs_dir().join("claude-skill/SKILL.md")).expect("SKILL.md");
    assert!(skill.starts_with("---\nname: windjammer"), "SKILL.md needs YAML frontmatter with a name");
    for cmd in ["wj check --json", "wj run --interpret", "wj test --interpret", "wj build", "wj docs"] {
        assert!(skill.contains(cmd), "SKILL.md must describe `{}`", cmd);
    }
    for f in ["templates/AGENTS.md", "templates/cursor-windjammer.mdc", "templates/GENERIC_AGENT_INSTRUCTIONS.md"] {
        let t = fs::read_to_string(docs_dir().join(f)).unwrap_or_else(|_| panic!("missing {}", f));
        assert!(t.contains("wj check --json") && t.contains("wj run --interpret"), "{} must state the loop", f);
        assert!(!t.to_lowercase().contains(concat!("co-", "authored-by")), "{} must not embed vendor attribution", f);
    }
}

/// The skill's own code block is executed like every other block under `docs/agent/` (`every_code_block_in_agent_docs_is_checked`),
/// so what `wj new` installs cannot teach code that does not run.
#[test]
fn the_shipped_skill_carries_an_executed_block_and_the_lessons() {
    let skill = fs::read_to_string(docs_dir().join("claude-skill/SKILL.md")).unwrap();
    let blocks = extract(&skill, "claude-skill/SKILL.md");
    assert!(blocks.iter().any(|b| b.kind == "windjammer"), "SKILL.md must carry an executed program block");
    assert!(blocks.iter().all(|b| check_block(b).is_none()), "every code block in SKILL.md must pass");
    for needle in ["wj run --verify", "wj run --compiled", "wj explain", "wj version", "defer", "Look things up"] {
        assert!(skill.contains(needle), "SKILL.md must mention `{needle}`");
    }
    assert!(skill.len() <= 6_000, "SKILL.md is {} bytes: keep it tight", skill.len());
    assert!(!skill.contains(".cursor"), "SKILL.md must not point at editor-specific paths");
}

fn wj_in(dir: &Path, args: &[&str]) -> std::process::Output {
    Command::new(WJ).current_dir(dir).args(args).output().unwrap()
}

#[test]
fn wj_new_writes_the_agent_files_byte_equal_to_the_sources() {
    let d = TempDir::new().unwrap();
    for template in ["cli", "lib", "web", "wasm"] {
        let name = format!("proj-{template}");
        let o = wj_in(d.path(), &["new", &name, "--template", template]);
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        let root = d.path().join(&name);
        assert_eq!(fs::read(root.join("AGENTS.md")).unwrap(), fs::read(docs_dir().join("templates/AGENTS.md")).unwrap(), "{template}");
        assert_eq!(
            fs::read(root.join(".claude/skills/windjammer/SKILL.md")).unwrap(),
            fs::read(docs_dir().join("claude-skill/SKILL.md")).unwrap(),
            "{template}"
        );
    }
    let o = wj_in(d.path(), &["new", "bare", "--no-agent-files"]);
    assert!(o.status.success());
    assert!(!d.path().join("bare/AGENTS.md").exists() && !d.path().join("bare/.claude").exists());
}

#[test]
fn wj_agent_install_is_idempotent_and_respects_an_edited_agents_md() {
    let d = TempDir::new().unwrap();
    let out = |o: &std::process::Output| String::from_utf8_lossy(&o.stdout).to_string();
    let first = wj_in(d.path(), &["agent", "install"]);
    assert!(first.status.success() && out(&first).contains("created"), "{}", out(&first));
    let snapshot = |p: &str| fs::read(d.path().join(p)).unwrap();
    let before = (snapshot("AGENTS.md"), snapshot(".claude/skills/windjammer/SKILL.md"));
    let second = wj_in(d.path(), &["agent", "install"]);
    assert!(second.status.success());
    assert!(out(&second).contains("unchanged") && !out(&second).contains("created") && !out(&second).contains("updated"), "{}", out(&second));
    assert_eq!(before, (snapshot("AGENTS.md"), snapshot(".claude/skills/windjammer/SKILL.md")), "a second install must change nothing");

    fs::write(d.path().join("AGENTS.md"), "my rules\n").unwrap();
    fs::write(d.path().join(".claude/skills/windjammer/SKILL.md"), "stale\n").unwrap();
    let third = wj_in(d.path(), &["agent", "install"]);
    assert!(out(&third).contains("kept"), "{}", out(&third));
    assert_eq!(snapshot("AGENTS.md"), b"my rules\n");
    assert_eq!(snapshot(".claude/skills/windjammer/SKILL.md"), before.1, "the skill is always refreshed");
    assert!(wj_in(d.path(), &["agent", "install", "--force"]).status.success());
    assert_eq!(snapshot("AGENTS.md"), before.0);

    assert!(!wj_in(d.path(), &["agent", "install", "missing-dir"]).status.success());
}

// ---------------------------------------------------------------------------------------------------------------
// Signature drift: the signature block in SKILL.md is generated from agent_index/builtins.txt, the index `wj docs`
// serves (scripts/wj/skill_signatures.wj), so a taught form cannot change there without the skill changing. The script
// also holds each taught signature against docs/std_surface.toml, and agent_index_builtins_coverage_test.rs requires
// every taught key to be registered by the interpreter.
// ---------------------------------------------------------------------------------------------------------------

fn skill_files() -> (PathBuf, PathBuf, PathBuf) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    (
        root.join("docs/agent/claude-skill/SKILL.md"),
        root.join("agent_index/builtins.txt"),
        root.join("docs/agent/claude-skill/signatures.txt"),
    )
}

/// The block between the markers, one string per line (panics when the markers are missing).
fn skill_signature_block(skill: &str) -> Vec<String> {
    assert_eq!(
        skill.lines().filter(|l| l.starts_with("<!-- skill-signatures:begin")).count(),
        1,
        "SKILL.md needs exactly one `skill-signatures:begin` marker (a second, stale block would go unchecked)"
    );
    let mut lines = skill.lines();
    assert!(
        lines
            .by_ref()
            .any(|l| l.starts_with("<!-- skill-signatures:begin")),
        "SKILL.md needs its `skill-signatures:begin` marker"
    );
    let inner: Vec<String> = lines
        .by_ref()
        .take_while(|l| !l.starts_with("<!-- skill-signatures:end"))
        .map(str::to_string)
        .collect();
    assert!(
        !inner.is_empty(),
        "SKILL.md needs a `skill-signatures:end` marker after the begin marker"
    );
    inner
}

/// Independent of the generator: every signature in the block is a verbatim `builtins.txt` declaration, and every
/// taught key names an existing declaration. Always runs (no ecosystem checkout needed).
#[test]
fn skill_signature_block_only_holds_declared_signatures() {
    let (skill, builtins, taught) = skill_files();
    let block = skill_signature_block(&fs::read_to_string(skill).unwrap());
    let builtins = fs::read_to_string(builtins).unwrap();
    let taught: Vec<String> = fs::read_to_string(taught)
        .unwrap()
        .lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
        .map(|l| l.trim().to_string())
        .collect();
    assert_eq!(block.len(), taught.len(), "one block line per taught entry");
    for (line, key) in block.iter().zip(&taught) {
        let (kind, name) = key
            .split_once(" | ")
            .expect("taught entries are `kind | name`");
        let sig = line
            .strip_prefix(&format!("- {kind}: `"))
            .and_then(|r| r.strip_suffix('`'))
            .unwrap_or_else(|| panic!("block line `{line}` does not match taught entry `{key}`"));
        let declared = builtins
            .lines()
            .any(|b| b.starts_with(&format!("{kind} | {name} | {sig} | ")));
        assert!(declared, "`{sig}` is not declared as `{key}` in agent_index/builtins.txt: regenerate the block with scripts/wj/skill_signatures.wj --write");
    }
}

/// scripts/wj/wj.toml resolves its packages from windjammer-ecosystem, so `wj run` needs it even for a script that imports
/// none. Without it the generator tests skip, unless WJ_REQUIRE_TOOLCHAINS is set: then a missing checkout fails.
fn ecosystem_present() -> bool {
    let present = std::env::var_os("WJ_ECOSYSTEM").is_some()
        || Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("windjammer-ecosystem/packages")
            .is_dir();
    if !present {
        let require = std::env::var("WJ_REQUIRE_TOOLCHAINS")
            .map(|v| !v.is_empty() && v != "0")
            .unwrap_or(false);
        assert!(!require, "windjammer-ecosystem is not available (set WJ_ECOSYSTEM) and WJ_REQUIRE_TOOLCHAINS is set");
        eprintln!("SKIPPED: windjammer-ecosystem is not available (set WJ_ECOSYSTEM or check it out at the repository root)");
    }
    present
}

fn skill_signatures(extra: &[&str], files: Option<(&Path, &Path, &Path)>) -> (bool, String) {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/wj/skill_signatures.wj");
    let mut cmd = Command::new(WJ);
    cmd.args(["run", "--interpret"])
        .arg(script)
        .current_dir(env!("CARGO_MANIFEST_DIR"));
    if let Some((s, b, t)) = files {
        cmd.arg(s).arg(b).arg(t);
    }
    let o = cmd.args(extra).output().unwrap();
    (
        o.status.success(),
        format!(
            "{}{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        ),
    )
}

#[test]
fn skill_signature_block_matches_the_generator() {
    if !ecosystem_present() {
        return;
    }
    let (ok, out) = skill_signatures(&["--check"], None);
    assert!(ok, "SKILL.md's signature block is stale; run `wj run --interpret scripts/wj/skill_signatures.wj --write`:\n{out}");
}

/// The gate must be able to fail: a renamed or removed form in builtins.txt and a hand-edited block are each reported,
/// and the generator's own mutant selftest (missing marker, stale second block, key typo, duplicate declaration,
/// disagreement with docs/std_surface.toml, a removed spelling taught) passes.
#[test]
fn skill_signature_drift_is_detected() {
    if !ecosystem_present() {
        return;
    }
    let (skill, builtins, taught) = skill_files();
    let d = TempDir::new().unwrap();
    let write = |name: &str, text: String| {
        let p = d.path().join(name);
        fs::write(&p, text).unwrap();
        p
    };
    let b = fs::read_to_string(&builtins).unwrap();
    let s = fs::read_to_string(&skill).unwrap();
    assert!(
        b.contains("v.len() -> int") && s.contains("`v.len() -> int`"),
        "the mutants need the Vec.len form taught"
    );

    let renamed = write(
        "builtins-renamed.txt",
        b.replace("v.len() -> int", "v.length() -> int"),
    );
    let (ok, out) = skill_signatures(&["--check"], Some((&skill, &renamed, &taught)));
    assert!(
        !ok && out.contains("differs from agent_index/builtins.txt"),
        "a renamed form must be reported:\n{out}"
    );

    let removed = write(
        "builtins-removed.txt",
        b.lines()
            .filter(|l| !l.starts_with("Vec | len | "))
            .collect::<Vec<_>>()
            .join("\n"),
    );
    let (ok, out) = skill_signatures(&["--check"], Some((&skill, &removed, &taught)));
    assert!(
        !ok && out.contains("not declared in builtins.txt"),
        "a removed form must be reported:\n{out}"
    );

    let edited = write(
        "skill-edited.md",
        s.replace("`v.len() -> int`", "`v.size() -> int`"),
    );
    let (ok, _) = skill_signatures(&["--check"], Some((&edited, &builtins, &taught)));
    assert!(!ok, "a hand-edited block must be reported");

    let (ok, out) = skill_signatures(&["--selftest"], None);
    assert!(ok, "{out}");
}
