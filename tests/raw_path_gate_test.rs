//! Gate: no test writes a path raw into a generated `wj.toml`, `Cargo.toml` or source file. On Windows the backslashes of
//! `C:\Users\...` are escapes in a TOML or Windjammer string, so such a test fails there and passes everywhere else.
//!
//! The scan is `tests/common/raw_path_scan.rs` (what it follows is written there). The fix is always the same: spell the path with
//! `path_to_toml_string` or `path_to_wj_string_literal` from `tests/common/plain_paths.rs`.
//!
//! Not seen, because nothing in the file shows it: a path a helper in another file returns as text (unless it starts a TOML
//! `path = "..."`), a template read from a data file and filled with `.replace`, and a macro of a test's own that wraps `format!`.

#[path = "common/plain_paths.rs"]
mod plain_paths;
#[path = "common/raw_path_scan.rs"]
mod raw_path_scan;

use plain_paths::{path_to_toml_string, path_to_wj_string_literal};
use raw_path_scan::{scan, Report, Why, HELPERS};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// The one file that may define the helpers.
const HELPER_FILE: &str = "tests/common/plain_paths.rs";

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .flatten()
    {
        let p = e.path();
        if p.is_dir() {
            rust_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

/// Every Rust file under `root/tests` that parses, with its path from `root` (`/` separators) and its text.
fn test_sources(root: &Path) -> Vec<(String, String)> {
    let mut files = Vec::new();
    rust_files(&root.join("tests"), &mut files);
    files.sort();
    files
        .iter()
        .map(|f| {
            let rel = f
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            let text = std::fs::read_to_string(f).unwrap_or_else(|e| panic!("{rel}: {e}"));
            (rel, text)
        })
        .collect()
}

/// The findings of one file, one line each.
fn findings(rel: &str, report: &Report) -> Vec<String> {
    let mut seen = BTreeSet::new();
    report
        .sites
        .iter()
        .filter(|s| !(s.why == Why::SecondHelper && rel == HELPER_FILE))
        .filter(|s| seen.insert((s.line, s.why)))
        .map(|s| {
            let what = match s.why {
                Why::RawPath => format!(
                    "a raw path ({}) goes into generated text after `{}`",
                    s.code, s.text
                ),
                Why::Untraced => format!(
                    "`{}` starts a TOML path and is not spelled by a helper, after `{}`",
                    s.code, s.text
                ),
                Why::SecondHelper => format!("a second `{}`; use the one in {HELPER_FILE}", s.code),
            };
            format!("{rel}:{}: {what}", s.line)
        })
        .collect()
}

/// Scans the sources; `Err` lists what is wrong. A scan that sees no templates or no helper in use is wrong too.
fn gate(sources: &[(String, String)]) -> Result<(), String> {
    let (mut found, mut templates, mut accepted) = (Vec::new(), 0, 0);
    for (rel, text) in sources {
        match scan(text) {
            Ok(r) => {
                templates += r.templates;
                accepted += r.accepted.len();
                found.extend(findings(rel, &r));
            }
            Err(e) => found.push(format!("{rel}: does not parse, so it was not scanned: {e}")),
        }
    }
    if !found.is_empty() {
        return Err(format!(
            "{} place(s) write a path into a generated file without a helper. Use `path_to_toml_string` (manifests) or \
             `path_to_wj_string_literal` (Windjammer source) from {HELPER_FILE}:\n{}",
            found.len(),
            found.join("\n")
        ));
    }
    if sources.len() < 500 || templates < 1000 || accepted < 40 {
        return Err(format!(
            "the scan is blind: {} files, {templates} texts, {accepted} paths spelled by a helper",
            sources.len()
        ));
    }
    Ok(())
}

#[test]
fn no_test_writes_a_raw_path_into_a_generated_file() {
    if let Err(e) = gate(&test_sources(Path::new(env!("CARGO_MANIFEST_DIR")))) {
        panic!("{e}");
    }
}

#[test]
fn a_scan_that_sees_nothing_fails() {
    assert!(gate(&[]).unwrap_err().contains("blind"));
    let empty: Vec<_> = (0..600)
        .map(|i| (format!("tests/f{i}.rs"), "fn f() {}".to_string()))
        .collect();
    assert!(gate(&empty).unwrap_err().contains("blind"));
    let broken = [("tests/x.rs".to_string(), "fn f( {".to_string())];
    assert!(gate(&broken).unwrap_err().contains("does not parse"));
}

/// Takes the helper out of every place in the tree that uses one for generated text: each must become a finding.
#[test]
fn every_use_of_a_helper_is_found_when_the_helper_is_taken_out() {
    let mut taken_out = 0;
    for (rel, text) in test_sources(Path::new(env!("CARGO_MANIFEST_DIR"))) {
        if rel == HELPER_FILE || !HELPERS.iter().any(|h| text.contains(h)) {
            continue;
        }
        let accepted = scan(&text).unwrap().accepted;
        if accepted.is_empty() {
            continue;
        }
        // a method that shares a helper's name (`Scratch::file_url`) is not the helper
        let raw = HELPERS.iter().fold(text, |t, h| {
            t.replace(&format!(".{h}("), ".other(")
                .replace(&format!("{h}("), "Path::display(")
        });
        let Ok(report) = scan(&raw) else {
            panic!("{rel}: the mutant does not parse")
        };
        let found: BTreeSet<usize> = report.sites.iter().map(|s| s.line).collect();
        let missed: Vec<_> = accepted.difference(&found).collect();
        assert!(
            missed.is_empty(),
            "{rel}: not found without the helper: lines {missed:?}"
        );
        taken_out += accepted.len();
    }
    assert!(taken_out >= 40, "only {taken_out} uses were tried");
}

// ---------------------------------------------------------------------------------------------
// planted forms
// ---------------------------------------------------------------------------------------------

/// Function bodies that write `RAW`, a path, into a manifest or a source file. `dir` is a directory.
const PLANTS: &[(&str, &str)] = &[
    (
        "display in a wj.toml",
        r#"write("wj.toml", &format!("[dependencies]\nlib = {{ path = \"{}\" }}\n", RAW));"#,
    ),
    (
        "raw string template",
        r##"let p = RAW; write("Cargo.toml", &format!(r#"lib = {{ path = "{p}" }}"#));"##,
    ),
    (
        "through a variable",
        r#"let any = RAW; let s = any.to_string(); write("wj.toml", &format!("path = \"{s}\"\n"));"#,
    ),
    (
        "numbered and named arguments",
        r#"write("wj.toml", &format!("a = \"{0}\"\npath = \"{x}\"\n", 1, x = RAW));"#,
    ),
    (
        "followed by more path",
        r#"write("wj.toml", &format!("path = \"{}/libs/a\"\n", RAW));"#,
    ),
    (
        "a capability list",
        r#"write("wj.toml", &format!("fs.read = [\"./x\", \"{}/**\"]\n", RAW));"#,
    ),
    (
        "a TOML literal string",
        r#"write("wj.toml", &format!("path = '{}'\n", RAW));"#,
    ),
    (
        "a TOML string of several lines",
        r#"write("wj.toml", &format!("text = \"\"\"\n{}\n\"\"\"\n", RAW));"#,
    ),
    (
        "write! into a buffer",
        r#"let mut s = String::new(); write!(s, "path = \"{}\"\n", RAW).unwrap();"#,
    ),
    (
        "a call in Windjammer source",
        r#"write("main.wj", &format!("fn main() {{\n    fs::read(\"{}\")\n}}\n", RAW));"#,
    ),
    (
        "between escaped quotes in Windjammer source",
        r#"write("main.wj", &format!("fn main() {{\n    run(\"ls \\\"{}\\\"\")\n}}\n", RAW));"#,
    ),
    (
        "a let in Windjammer source",
        r#"write("main.wj", &format!("fn main() {{\n    let root = \"{}\"\n}}\n", RAW));"#,
    ),
    (
        "a second argument on its own line",
        r#"write("main.wj", &format!("f(\n    1,\n    \"{}\"\n)\n", RAW));"#,
    ),
    (
        "a #[path] in Rust source",
        r##"write("lib.rs", &format!("#[path = \"{}\"]\nmod m;\n", RAW));"##,
    ),
    (
        "a marker replaced",
        r#"let t = "path = \"@DIR@\"\n"; write("wj.toml", &t.replace("@DIR@", &RAW.to_string()));"#,
    ),
    (
        "two pieces joined with +",
        r#"write("wj.toml", &("path = \"".to_string() + &RAW.to_string() + "\"\n"));"#,
    ),
    (
        "push_str",
        r#"let mut s = String::from("path = \""); s.push_str(&RAW.to_string()); s.push('"'); write("wj.toml", &s);"#,
    ),
    (
        "+=",
        r#"let mut s = String::from("path = \""); s += &RAW.to_string(); write("wj.toml", &s);"#,
    ),
    (
        "concat of a list",
        r#"write("wj.toml", &["path = \"", &RAW.to_string(), "\"\n"].concat());"#,
    ),
    (
        "join of a list",
        r#"write("wj.toml", &vec!["path = \"".to_string(), RAW.to_string(), "\"".to_string()].join(""));"#,
    ),
    (
        "quotes added first",
        r#"let q = format!("\"{}\"", RAW); write("wj.toml", &format!("[lib]\npath = {q}\n"));"#,
    ),
    (
        "inside an assert",
        r#"assert!(build(&format!("path = \"{}\"\n", RAW)), "builds");"#,
    ),
    (
        "inside a macro with its own syntax",
        r#"table! { key => format!("path = \"{}\"\n", RAW); }"#,
    ),
    (
        "one branch of an if",
        r#"let p = if quick { "../a".to_string() } else { RAW.to_string() }; write("wj.toml", &format!("path = \"{p}\"\n"));"#,
    ),
    (
        "a closure's parameter",
        r#"let toml = |p: &str| format!("path = \"{p}\"\n"); write("wj.toml", &toml(&RAW.to_string()));"#,
    ),
    (
        "if let",
        r#"if let Some(p) = Some(RAW.to_string()) { write("wj.toml", &format!("a = 1\nx = \"{p}\"\n")); }"#,
    ),
    (
        "a loop over a list",
        r#"for p in ["../a".to_string(), RAW.to_string()] { write("wj.toml", &format!("x = \"{p}\"\n")); }"#,
    ),
    (
        "a struct field",
        r#"let f = Fixture { root: RAW.to_string() }; write("main.wj", &format!("read(\"{}\")\n", f.root));"#,
    ),
];

/// The spellings of a raw path.
const RAW: &[&str] = &[
    "dir.display()",
    "dir.join(\"lib\").to_string_lossy()",
    "dir.to_str().unwrap()",
    "dir.canonicalize().unwrap().display()",
    "dir.as_os_str().to_str().expect(\"utf-8\")",
    "Path::display(dir)",
    "env!(\"CARGO_MANIFEST_DIR\")",
    "concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/crates\")",
    "std::env::var(\"HOME\").unwrap()",
    "format!(\"{}/lib\", dir.display())",
    // by hand: the verbatim prefix stays, as `//?/`
    "dir.display().to_string().replace('\\\\', \"/\")",
];

fn planted(body: &str, raw: &str) -> String {
    format!(
        "fn f(dir: &Path, quick: bool) {{\n{}\n}}\n",
        body.replace("RAW", raw)
    )
}

#[test]
fn every_planted_form_is_found_in_every_spelling() {
    for (form, body) in PLANTS {
        for raw in RAW {
            let code = planted(body, raw);
            let r = scan(&code).unwrap_or_else(|e| panic!("{form}: {e}\n{code}"));
            assert!(
                r.sites.iter().any(|s| s.why == Why::RawPath),
                "{form}, {raw}: not found in\n{code}\n{r:?}"
            );
        }
    }
}

#[test]
fn the_same_forms_with_a_helper_are_accepted() {
    for (form, body) in PLANTS {
        for helper in [
            "plain_paths::path_to_toml_string(dir)",
            "path_to_wj_string_literal(&dir.join(\"lib\"))",
        ] {
            let code = planted(body, helper);
            let r = scan(&code).unwrap();
            assert!(
                r.sites.is_empty(),
                "{form}, {helper}: {:?}\n{code}",
                r.sites
            );
            assert!(
                !r.accepted.is_empty(),
                "{form}, {helper}: the scan never looked at it\n{code}"
            );
        }
    }
}

/// Values that travel between functions of one file.
#[test]
fn a_path_is_followed_through_functions_and_constants() {
    for (form, code) in [
        (
            "a function's result",
            r#"fn slash(p: &Path) -> String { p.to_string_lossy().replace('\\', "/") } fn f(d: &Path) { write(&format!("x = \"{}\"", slash(d))); }"#,
        ),
        (
            "a function's parameter",
            r#"fn dep(p: &str) -> String { format!("x = \"{p}\"") } fn f(d: &Path) { write(&dep(d.to_str().unwrap())); }"#,
        ),
        (
            "a method's parameter",
            r#"impl P { fn dep(&self, p: &str) -> String { format!("x = \"{p}\"") } } fn f(q: P, d: &Path) { q.dep(&d.display().to_string()); }"#,
        ),
        (
            "a constant",
            r#"const ROOT: &str = env!("CARGO_MANIFEST_DIR"); fn f() { write(&format!("x = \"{ROOT}\"")); }"#,
        ),
        (
            "a template constant",
            r#"const T: &str = "read(\"{DIR}/a\")"; fn f(d: &Path) { write(&T.replace("{DIR}", &d.to_string_lossy())); }"#,
        ),
        (
            "a template that comes in as a parameter",
            r#"const T: &str = "read(\"{DIR}/a\")"; pub fn f(d: &Path, src: &str) { write(&src.replace("{DIR}", &d.to_string_lossy())); }"#,
        ),
        (
            "a template in a table",
            r#"const T: &[(&str, &str)] = &[("a", "read(\"$ROOT/a\")")]; fn f(d: &Path) { let s = |t: &str| t.replace("$ROOT", &d.display().to_string()); for (_, t) in T { write(&s(t)); } }"#,
        ),
    ] {
        let r = scan(code).unwrap();
        assert!(
            r.sites.iter().any(|s| s.why == Why::RawPath),
            "{form}: not found\n{r:?}"
        );
    }
}

/// `path = "` takes only a helper's result or literal text, whatever the value is called or however it was made.
#[test]
fn a_toml_path_from_an_unknown_value_is_found() {
    for code in [
        r#"fn f(d: &str) { write(&format!("lib = {{ path = \"{d}\" }}")); }"#,
        r#"fn f() { write(&format!("path = \"{}\"", other::runtime_path_text())); }"#,
        r#"fn f(d: &str) { write(&format!("[dependencies.x]\npath = \"{d}/lib\"")); }"#,
        r#"fn f(d: &str) { write(&format!("\"path\" = \"{d}\"")); }"#,
    ] {
        let whys: Vec<Why> = scan(code)
            .unwrap()
            .sites
            .into_iter()
            .map(|s| s.why)
            .collect();
        assert_eq!(whys, [Why::Untraced], "{code}");
    }
}

#[test]
fn text_that_is_no_generated_value_is_left_alone() {
    for code in [
        // sentences, URLs, arguments, shell text
        r#"fn f(d: &Path) { let m = format!("cannot read \"{}\"", d.display()); }"#,
        r#"fn f(d: &Path) { let m = format!("{}: no such file", d.display()); }"#,
        r#"fn f(d: &Path) { cmd.arg(format!("fs.read={}/**", d.display())); }"#,
        r#"fn f(d: &Path) { write("run.sh", &format!("exec \"{}\" run", d.display())); }"#,
        // panics and asserts build no file
        r#"fn f(d: &Path) { assert!(d.exists(), "path = \"{}\"", d.display()); }"#,
        // `{:?}` writes its own quotes and escapes the backslashes
        r#"fn f(d: &Path) { write(&format!("path = {:?}\n", d)); }"#,
        // the other way round: a path taken out of a text
        r#"fn f(d: &Path) { let t = "path = \"x\"".replace(&d.display().to_string(), "<dir>"); }"#,
        // one component of a path, a relative path written by hand, a number
        r#"fn f(d: &Path) { write(&format!("name = \"{}\"", d.file_name().unwrap().to_string_lossy())); }"#,
        r#"fn f(i: usize) { write(&format!("lib = {{ path = \"../dep{i}\" }}")); }"#,
        r#"fn f() { for d in ["a", "b"] { write(&format!("path = \"{d}\"")); } }"#,
        r#"fn f(n: &str) { write(&format!("name = \"{n}\"")); }"#,
        // a later binding with the same name, and one in a block that has ended
        r#"fn f(d: &Path) { let p = d.display().to_string(); let p = path_to_toml_string(d); write(&format!("path = \"{p}\"")); }"#,
        r#"fn f(d: &Path) { let p = "../a"; { let p = d.display(); } write(&format!("path = \"{p}\"")); }"#,
        // a stray quote ends with its line, and Windjammer's own `let path`
        r#"fn f(d: &Path) { write("run.sh", &format!("note = \"\ncp {} .\n", d.display())); }"#,
        r#"fn f(n: &str) { write("main.wj", &format!("let path = \"{n}\"")); }"#,
    ] {
        let r = scan(code).unwrap();
        assert!(r.sites.is_empty(), "{code}\n{:?}", r.sites);
    }
}

#[test]
fn a_second_helper_is_found() {
    let code = "fn path_to_toml_string(p: &Path) -> String { p.display().to_string() }";
    let report = scan(code).unwrap();
    assert_eq!(findings("tests/x_test.rs", &report).len(), 1);
    assert!(findings(HELPER_FILE, &report).is_empty());
}

/// Why the rule exists, judged by the readers themselves: the TOML parser and the Windjammer lexer do not get the raw spelling
/// back, and they do get the helper's.
#[test]
fn the_readers_lose_a_raw_windows_path_and_keep_the_helpers() {
    use windjammer::lexer::{Lexer, Token};
    let toml_reads = |s: &str| {
        toml::from_str::<toml::Value>(&format!("path = \"{s}\""))
            .ok()
            .and_then(|v| Some(v.get("path")?.as_str()?.to_string()))
    };
    let lexer_reads = |s: &str| match Lexer::new(&format!("\"{s}\""))
        .tokenize()
        .into_iter()
        .next()
    {
        Some(Token::StringLiteral(t)) => Some(t),
        _ => None,
    };
    for (path, want) in [
        (r"C:\Users\new\table", "C:/Users/new/table"),
        (r"\\?\C:\Users\runner\x", "C:/Users/runner/x"),
        (r"D:\a\target\release", "D:/a/target/release"),
    ] {
        assert_ne!(
            toml_reads(path).as_deref(),
            Some(path),
            "TOML reads {path} as written"
        );
        assert_ne!(
            lexer_reads(path).as_deref(),
            Some(path),
            "the lexer reads {path} as written"
        );
        assert_eq!(
            toml_reads(&path_to_toml_string(Path::new(path))).as_deref(),
            Some(want)
        );
        assert_eq!(
            lexer_reads(&path_to_wj_string_literal(Path::new(path))).as_deref(),
            Some(want)
        );
    }
}
