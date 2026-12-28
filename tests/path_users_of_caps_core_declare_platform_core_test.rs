//! `caps_core/grant.rs` reaches `super::super::platform_core`, so every file that compiles `caps_core` (or `grant.rs`) with
//! `#[path]` must also declare a crate-root `platform_core` module. A missing one breaks the compile of every test in the
//! same `--test` target (it once lost ~8.7k tests), so this source scan names the file that lacks it.

use std::path::{Path, PathBuf};

fn rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            rs_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

/// Files in `files` that `#[path]`-include caps_core or grant.rs but declare no `platform_core` module.
fn missing(files: &[(String, String)]) -> Vec<String> {
    files
        .iter()
        .filter(|(_, src)| {
            let includes = src.lines().any(|l| {
                let l = l.trim();
                l.starts_with("#[path") && (l.contains("caps_core/") || l.contains("grant.rs"))
            });
            let declares = src.lines().any(|l| {
                let l = l.trim();
                l.starts_with("mod platform_core")
                    || l.starts_with("pub mod platform_core")
                    || l.starts_with("pub(crate) mod platform_core")
                    || (l.starts_with("use ") && l.contains("platform_core") && l.contains(';'))
            });
            includes && !declares
        })
        .map(|(n, _)| n.clone())
        .collect()
}

#[test]
fn every_path_user_of_caps_core_declares_platform_core() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let mut all = Vec::new();
    for d in ["tests", "src"] {
        rs_files(&root.join(d), &mut all);
    }
    let me = file!();
    let files: Vec<(String, String)> = all
        .iter()
        .filter(|p| !p.ends_with(Path::new(me).file_name().unwrap()))
        .filter_map(|p| Some((p.display().to_string(), std::fs::read_to_string(p).ok()?)))
        .collect();
    let bad = missing(&files);
    assert!(
        bad.is_empty(),
        "these #[path]-include caps_core but declare no `platform_core` module: {bad:?}"
    );
}

#[test]
fn the_scan_flags_a_file_without_platform_core() {
    let inc = "#[path = \"../crates/windjammer-runtime/src/caps_core/mod.rs\"]\nmod caps_core;\n"
        .to_string();
    let ok = format!("{inc}#[path = \"../x/platform_core/mod.rs\"]\nmod platform_core;\n");
    assert_eq!(missing(&[("a.rs".into(), inc.clone())]), vec!["a.rs".to_string()]);
    assert!(missing(&[("b.rs".into(), ok)]).is_empty());
    let used = format!("{inc}use crate::platform::platform_core;\n");
    assert!(missing(&[("c.rs".into(), used)]).is_empty());
}
