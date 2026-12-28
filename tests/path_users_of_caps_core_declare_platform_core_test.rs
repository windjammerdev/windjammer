//! `caps_core/grant.rs` reaches `super::super::platform_core`, so every file that compiles `caps_core` (or `grant.rs`) with
//! `#[path]` must also declare a crate-root `platform_core` module. A missing one breaks the compile of every test in the
//! same `--test` target (it once lost ~8.7k tests), so this source scan names the file that lacks it.

use std::path::{Path, PathBuf};

/// Files that `#[path]`-include caps_core today. The scan must reach each one, so a scan that reads nothing fails.
const KNOWN_USERS: [&str; 2] = [
    "tests/effects_decision_ttl_test.rs",
    "src/ir/effect_facts/mod.rs",
];

fn rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    // Skip unreadable entries: the suite writes scratch files under `tests/` while it runs. The floors in the scan
    // test keep a skipped read from turning the guard into a vacuous pass.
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

/// True when `src` has a `#[path]` attribute that includes caps_core or grant.rs.
fn includes_caps_core(src: &str) -> bool {
    src.lines().any(|l| {
        let l = l.trim();
        l.starts_with("#[path") && (l.contains("caps_core/") || l.contains("grant.rs"))
    })
}

/// True when the use tree `tree` (the text between `use` and `;`) binds the name `platform_core`.
fn use_tree_binds_platform_core(tree: &str) -> bool {
    let tree = tree.trim();
    if let (Some(open), true) = (tree.find('{'), tree.ends_with('}')) {
        let prefix = tree[..open].trim().trim_end_matches("::");
        let inner = &tree[open + 1..tree.len() - 1];
        let mut depth = 0usize;
        let mut start = 0usize;
        let mut items = Vec::new();
        for (i, c) in inner.char_indices() {
            match c {
                '{' => depth += 1,
                '}' => depth = depth.saturating_sub(1),
                ',' if depth == 0 => {
                    items.push(&inner[start..i]);
                    start = i + 1;
                }
                _ => {}
            }
        }
        items.push(&inner[start..]);
        return items.iter().any(|item| {
            let item = item.trim();
            if item == "self" {
                use_tree_binds_platform_core(prefix)
            } else if let Some(alias) = item.strip_prefix("self as ") {
                alias.trim() == "platform_core"
            } else {
                use_tree_binds_platform_core(item)
            }
        });
    }
    if let Some((_, alias)) = tree.rsplit_once(" as ") {
        return alias.trim() == "platform_core";
    }
    tree.rsplit("::").next().map(str::trim) == Some("platform_core")
}

/// True when `src` declares a `platform_core` module or brings one into scope by that name with a one-line `use`.
fn declares_platform_core(src: &str) -> bool {
    src.lines().any(|l| {
        let l = l.split("//").next().unwrap_or("").trim();
        if l.starts_with("mod platform_core")
            || l.starts_with("pub mod platform_core")
            || l.starts_with("pub(crate) mod platform_core")
        {
            return true;
        }
        let rest = l
            .strip_prefix("use ")
            .or_else(|| l.strip_prefix("pub use "))
            .or_else(|| l.strip_prefix("pub(crate) use "));
        match rest.and_then(|r| r.strip_suffix(';')) {
            Some(tree) => use_tree_binds_platform_core(tree),
            None => false,
        }
    })
}

/// Files in `files` that `#[path]`-include caps_core or grant.rs but declare no `platform_core` module.
fn missing(files: &[(String, String)]) -> Vec<String> {
    files
        .iter()
        .filter(|(_, src)| includes_caps_core(src) && !declares_platform_core(src))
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
    assert!(
        !files.is_empty(),
        "scanned 0 files under {root:?}: the guard would pass without checking anything"
    );
    for known in KNOWN_USERS {
        assert!(
            files
                .iter()
                .any(|(n, src)| Path::new(n).ends_with(known) && includes_caps_core(src)),
            "the scan of {} files under {root:?} did not read {known} as a caps_core #[path] user",
            files.len()
        );
    }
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
    assert_eq!(
        missing(&[("a.rs".into(), inc.clone())]),
        vec!["a.rs".to_string()]
    );
    assert!(missing(&[("b.rs".into(), ok)]).is_empty());
    let used = format!(
        "{inc}use crate::platform::platform_core; // reached as super::super::platform_core\n"
    );
    assert!(missing(&[("c.rs".into(), used)]).is_empty());
}

#[test]
fn the_use_arm_accepts_only_a_use_that_binds_platform_core() {
    for accepted in [
        "use crate::platform::platform_core;",
        "pub use crate::platform::platform_core;",
        "pub(crate) use crate::platform::platform_core;",
        "use crate::platform::platform_core; // trailing comment",
        "use crate::platform::platform_core as platform_core;",
        "use crate::platform::pc as platform_core;",
        "use crate::platform::{other, platform_core};",
        "use crate::platform::{platform_core as platform_core, other};",
        "use crate::{platform::{platform_core}, x};",
        "use crate::platform::platform_core::{self};",
        "use crate::platform::platform_core::{self, open_device};",
    ] {
        assert!(
            declares_platform_core(accepted),
            "should accept: {accepted}"
        );
    }
    for rejected in [
        "use crate::platform::platform_core::open_device;",
        "use super::super::platform_core::open_device;",
        "use crate::platform::platform_core::{open_device, sync_path};",
        "use crate::platform::platform_core as pc;",
        "use crate::platform::{platform_core as pc};",
        "use crate::platform::platform_core::*;",
        "use crate::platform::platform_core_ext;",
        "use crate::platform::platform_core",
        "// use crate::platform::platform_core;",
        "let platform_core = 1;",
    ] {
        assert!(
            !declares_platform_core(rejected),
            "should reject: {rejected}"
        );
    }
}
