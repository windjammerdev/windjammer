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
//! crate. This gate requires `build.rs` itself, scans `src/` and `build.rs` (and every module they reach) for
//! literal embed paths, adds the paths `build.rs` generates (`build_support/watched.rs`), and asserts every one is
//! matched by an `include` glob.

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
                    && seg(
                        &ps.chars().collect::<Vec<_>>(),
                        &s[0].chars().collect::<Vec<_>>(),
                    )
                    && segs(rest, &s[1..])
            }
        }
    }
    let p: Vec<&str> = pat.trim_start_matches("./").split('/').collect();
    let s: Vec<&str> = path.split('/').collect();
    // A pattern naming a directory covers everything below it, as cargo's `include` does; a pattern without
    // a slash matches at any depth.
    let starts: Vec<usize> = if p.len() == 1 {
        (0..s.len()).collect()
    } else {
        vec![0]
    };
    starts
        .iter()
        .any(|&k| segs(&p, &s[k..]) || (k + 1..s.len()).any(|n| segs(&p, &s[k..n])))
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

/// Quoted literal right after `prefix` (whitespace allowed) at each occurrence of `prefix` in `text`.
fn literals_after(text: &str, prefix: &str, close: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut rest = text;
    while let Some(i) = rest.find(prefix) {
        rest = &rest[i + prefix.len()..];
        let t = rest.trim_start();
        let t = t.strip_prefix('=').map_or(t, str::trim_start);
        if let Some(body) = t.strip_prefix('"') {
            if let Some(end) = body.find('"') {
                if body[end + 1..].trim_start().starts_with(close) {
                    found.push(body[..end].to_string());
                }
            }
        }
    }
    found
}

/// Names declared by `mod name;` (out-of-line modules).
fn mod_decls(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.lines() {
        let mut t = line.trim();
        if let Some(r) = t.strip_prefix("pub") {
            t = r.trim_start();
            if t.starts_with('(') {
                t = t.split_once(')').map_or("", |x| x.1).trim_start();
            }
        }
        if let Some(name) = t
            .strip_prefix("mod ")
            .and_then(|r| r.trim_end().strip_suffix(';'))
        {
            let name = name.trim();
            if !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_') {
                out.push(name.to_string());
            }
        }
    }
    out
}

/// Every file the package build reaches from `roots` through `include!`, `#[path = ".."]` and out-of-line `mod`
/// children, plus every `include_str!`/`include_bytes!` target found along the way: `(path, why)`.
fn reached_files(roots: &[PathBuf]) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    let mut seen: std::collections::BTreeSet<PathBuf> = Default::default();
    let mut queue: Vec<PathBuf> = roots.to_vec();
    while let Some(file) = queue.pop() {
        if !seen.insert(file.clone()) || !file.is_file() {
            continue;
        }
        let text = fs::read_to_string(&file).unwrap_or_default();
        let dir = file.parent().unwrap().to_path_buf();
        let from = rel_to_manifest(&file);
        for mac in ["include_str!(", "include_bytes!("] {
            for lit in literals_after(&text, mac, ")") {
                if !Path::new(&lit).is_absolute() {
                    out.push((
                        rel_to_manifest(&resolve(&dir, &lit)),
                        format!("{mac}) in {from}"),
                    ));
                }
            }
        }
        for lit in literals_after(&text, "include!(", ")") {
            let p = resolve(&dir, &lit);
            out.push((rel_to_manifest(&p), format!("include! in {from}")));
            queue.push(p);
        }
        for lit in literals_after(&text, "#[path", "]") {
            let p = resolve(&dir, &lit);
            out.push((rel_to_manifest(&p), format!("#[path] in {from}")));
            queue.push(p);
        }
        // Children of a module file: `dir/name.rs` or `dir/name/mod.rs`, next to it (mod.rs-style and
        // `#[path]` files) or under `dir/<stem>/` (ordinary files).
        let stem = file.file_stem().unwrap().to_string_lossy().into_owned();
        for name in mod_decls(&text) {
            for base in [dir.clone(), dir.join(&stem)] {
                for c in [
                    base.join(format!("{name}.rs")),
                    base.join(&name).join("mod.rs"),
                ] {
                    if c.is_file() {
                        out.push((rel_to_manifest(&c), format!("mod {name}; in {from}")));
                        queue.push(c);
                    }
                }
            }
        }
    }
    out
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

    // The build script must be packaged itself: cargo drops `package.build` when build.rs is not included, and the
    // lib's `include!(concat!(env!("OUT_DIR"), ..))` then fails. Everything it and the crate reach (its
    // build_support/ modules through `#[path]`/`mod`/`include!`, followed like src/**) must be in `include` too.
    embedded.push(("build.rs".into(), "package build script".into()));
    let mut roots = vec![root.join("build.rs")];
    rs_files(&root.join("src"), &mut roots);
    embedded.extend(reached_files(&roots));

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
            let p = if r.is_empty() {
                base.clone()
            } else {
                base.join(r)
            };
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
    assert!(!glob_match(
        "docs/agent/*.md",
        "docs/error_catalog_style.css"
    ));
    assert!(glob_match(
        "docs/error_catalog_style.css",
        "docs/error_catalog_style.css"
    ));
    assert!(glob_match("Cargo.toml", "Cargo.toml"));
    assert!(glob_match(
        "Cargo.toml",
        "crates/windjammer-runtime/Cargo.toml"
    ));
    assert!(!glob_match(
        "tools/docs_truth/**/*",
        "tests/common/arch_scan.rs"
    ));
    assert!(glob_match(
        "tools/docs_truth/**/*",
        "tools/docs_truth/mod.rs"
    ));
}

#[test]
fn path_modules_and_include_are_followed() {
    // Pins the transitive scan: src/bin/wj-docs.rs pulls in tools/docs_truth/mod.rs through #[path], its
    // children through `mod`, and gen_deps.rs reaches tests/common/arch_scan.rs through another #[path].
    let root = manifest_dir();
    let reached: Vec<String> = reached_files(&[root.join("src/bin/wj-docs.rs")])
        .into_iter()
        .map(|(p, _)| p)
        .collect();
    for want in [
        "tools/docs_truth/mod.rs",
        "tools/docs_truth/gen_deps.rs",
        "tests/common/arch_scan.rs",
    ] {
        assert!(reached.iter().any(|p| p == want), "not reached: {want}");
    }
    // Removing the tools/docs_truth entry must leave those files uncovered.
    let globs: Vec<String> = include_globs()
        .into_iter()
        .filter(|g| !g.starts_with("tools/docs_truth"))
        .collect();
    assert!(!globs
        .iter()
        .any(|g| glob_match(g, "tools/docs_truth/mod.rs")));
}

#[test]
fn build_script_and_its_modules_are_required() {
    // Pins the build-script side: build.rs is a required path, and the build_support/ modules it `#[path]`s are
    // reached and scanned like src/**.
    let root = manifest_dir();
    let reached: Vec<String> = reached_files(&[root.join("build.rs")])
        .into_iter()
        .map(|(p, _)| p)
        .collect();
    for want in [
        "build_support/content_key.rs",
        "build_support/build_key.rs",
        "build_support/stable_build.rs",
        "build_support/test_modules.rs",
        "build_support/watched.rs",
    ] {
        assert!(
            reached.iter().any(|p| p == want),
            "not reached from build.rs: {want}"
        );
    }
    let globs = include_globs();
    assert!(
        globs.iter().any(|g| glob_match(g, "build.rs")),
        "build.rs must be listed in Cargo.toml `include`"
    );
    // Dropping the explicit entries must leave them uncovered (no other glob hides a regression).
    let without: Vec<String> = globs
        .into_iter()
        .filter(|g| g != "build.rs" && !g.starts_with("build_support"))
        .collect();
    assert!(!without.iter().any(|g| glob_match(g, "build.rs")));
    assert!(!without
        .iter()
        .any(|g| glob_match(g, "build_support/watched.rs")));
}
