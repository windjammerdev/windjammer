#![cfg(any(
    not(any(
        feature = "parser_tests",
        feature = "analyzer_tests",
        feature = "codegen_tests",
        feature = "interpreter_tests",
        feature = "conformance_tests",
        feature = "integration_tests",
    )),
    feature = "integration_tests",
))]

//! `cargo package` / `cargo publish` build the crate from the files matched by `include` in Cargo.toml. A file that
//! `include_str!` / `include_bytes!` embeds but `include` misses compiles in the repo and fails in the packaged
//! crate. This gate scans `src/` and `build.rs` for literal embed paths, adds the paths `build.rs` generates
//! (`build_support/watched.rs`), and asserts every one is matched by an `include` glob.

#[allow(dead_code)]
#[path = "../build_support/watched.rs"]
mod watched;

use std::fs;
use std::path::{Path, PathBuf};

fn manifest_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// Glob match over `/`-separated paths: `*` within a segment, `**` across segments, `?` one character.
fn glob_match(pat: &str, path: &str) -> bool {
    fn seg(p: &[char], s: &[char]) -> bool {
        match p.split_first() {
            None => s.is_empty(),
            Some(('*', rest)) => (0..=s.len()).any(|i| seg(rest, &s[i..])),
            Some(('?', rest)) => !s.is_empty() && seg(rest, &s[1..]),
            Some((c, rest)) => s.first() == Some(c) && seg(rest, &s[1..]),
        }
    }
    fn segs(p: &[&str], s: &[&str]) -> bool {
        match p.split_first() {
            None => s.is_empty(),
            Some((&"**", rest)) => (0..=s.len()).any(|i| segs(rest, &s[i..])),
            Some((ps, rest)) => {
                !s.is_empty()
                    && seg(&ps.chars().collect::<Vec<_>>(), &s[0].chars().collect::<Vec<_>>())
                    && segs(rest, &s[1..])
            }
        }
    }
    let p: Vec<&str> = pat.trim_start_matches("./").split('/').collect();
    let s: Vec<&str> = path.split('/').collect();
    // A pattern naming a directory covers everything below it, as cargo's `include` does.
    segs(&p, &s) || (1..s.len()).any(|n| segs(&p, &s[..n]))
}

fn include_globs() -> Vec<String> {
    let text = fs::read_to_string(manifest_dir().join("Cargo.toml")).expect("read Cargo.toml");
    let doc: toml::Value = toml::from_str(&text).expect("parse Cargo.toml");
    doc["package"]["include"]
        .as_array()
        .expect("[package] include must be a list")
        .iter()
        .map(|v| v.as_str().expect("include entry is a string").to_string())
        .collect()
}

fn rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            rs_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

fn all_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            all_files(&p, out);
        } else {
            out.push(p);
        }
    }
}

/// Lexically resolve `rel` against `base_dir` (no filesystem access, so `..` is folded textually).
fn resolve(base_dir: &Path, rel: &str) -> PathBuf {
    let mut out = PathBuf::new();
    for c in base_dir.join(rel).components() {
        match c {
            std::path::Component::ParentDir => {
                out.pop();
            }
            std::path::Component::CurDir => {}
            c => out.push(c.as_os_str()),
        }
    }
    out
}

/// Every `include_str!("lit")` / `include_bytes!("lit")` in `src`, as `(file, literal)`.
fn literal_embeds(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    for mac in ["include_str!(", "include_bytes!("] {
        let mut rest = text;
        while let Some(i) = rest.find(mac) {
            rest = &rest[i + mac.len()..];
            let t = rest.trim_start();
            if let Some(body) = t.strip_prefix('"') {
                if let Some(end) = body.find('"') {
                    found.push(body[..end].to_string());
                }
            }
        }
    }
    found
}

fn rel_to_manifest(p: &Path) -> String {
    p.strip_prefix(manifest_dir())
        .unwrap_or(p)
        .to_string_lossy()
        .replace('\\', "/")
}

#[test]
fn every_embedded_file_is_covered_by_cargo_include() {
    let root = manifest_dir();
    let globs = include_globs();
    let mut embedded: Vec<(String, String)> = Vec::new(); // (path, why)

    let mut sources = vec![root.join("build.rs")];
    rs_files(&root.join("src"), &mut sources);
    for file in &sources {
        let text = fs::read_to_string(file).unwrap_or_default();
        let dir = file.parent().unwrap();
        for lit in literal_embeds(&text) {
            // `include_str!(concat!(env!(..), ..))` and generated absolute paths are not literals here.
            if Path::new(&lit).is_absolute() || lit.contains('{') {
                continue;
            }
            let p = resolve(dir, &lit);
            embedded.push((
                rel_to_manifest(&p),
                format!("include in {}", rel_to_manifest(file)),
            ));
        }
    }

    // Paths build.rs generates `include_str!`/`include_bytes!` for, from build_support/watched.rs.
    for &(_, dir, ext) in watched::DOCS_SOURCES {
        let mut files = Vec::new();
        all_files(&root.join(dir), &mut files);
        for f in files {
            let rel = rel_to_manifest(&f);
            let direct = f.parent() == Some(root.join(dir).as_path());
            if direct && f.extension().is_some_and(|x| x == ext) {
                embedded.push((rel, "build.rs docs source".into()));
            }
        }
    }
    embedded.push((
        watched::DOCS_BUILTINS.to_string(),
        "build.rs docs builtins".into(),
    ));
    for &(_, dir, roots) in watched::EMBEDDED_ASSETS {
        for r in roots {
            let base = root.join(dir);
            let p = if r.is_empty() { base.clone() } else { base.join(r) };
            let mut files = Vec::new();
            if p.is_dir() {
                all_files(&p, &mut files);
            } else if p.is_file() {
                files.push(p);
            }
            for f in files {
                embedded.push((rel_to_manifest(&f), "build.rs embedded asset".into()));
            }
        }
    }

    assert!(
        embedded.len() > 20,
        "scan found only {} embedded paths; the scanner is broken",
        embedded.len()
    );
    let missing: Vec<String> = embedded
        .iter()
        .filter(|(p, _)| root.join(p).exists() && !globs.iter().any(|g| glob_match(g, p)))
        .map(|(p, why)| format!("  {p} ({why})"))
        .collect();
    assert!(
        missing.is_empty(),
        "embedded files not matched by any `include` glob in Cargo.toml (cargo package would fail):\n{}",
        missing.join("\n")
    );
}

#[test]
fn glob_matcher_semantics() {
    assert!(glob_match("src/**/*", "src/a/b/c.rs"));
    assert!(glob_match("src/**/*", "src/c.rs"));
    assert!(glob_match("docs/agent/*.md", "docs/agent/x.md"));
    assert!(!glob_match("docs/agent/*.md", "docs/agent/sub/x.md"));
    assert!(!glob_match("docs/agent/*.md", "docs/error_catalog_style.css"));
    assert!(glob_match("docs/error_catalog_style.css", "docs/error_catalog_style.css"));
    assert!(glob_match("Cargo.toml", "Cargo.toml"));
    assert!(!glob_match("Cargo.toml", "crates/windjammer-runtime/Cargo.toml"));
}
