//! Test-module discovery for the consolidated test binaries (`tests/all.rs`, `tests/all_1.rs`, ...).
//!
//! Shared by `build.rs` (which generates the module lists) and
//! `tests/build_test_module_discovery_test.rs` (which checks the rule), via `#[path]`.
//!
//! Rule:
//!   * every top-level `tests/*.rs` except the shard entry points (`all.rs`, `all_1.rs`, ...) is a module named after its
//!     file stem;
//!   * every `.rs` file in a sub-directory that contains a `#[test]` is a module named after its
//!     path (`sub/dir/file.rs` -> `sub__dir__file`);
//!   * `common/` and `fixtures/` (shared helpers and data), hidden directories and
//!     `*.expected.rs` snapshot data are never modules;
//!   * two files that map to the same module name are an error, never a silent overwrite.
//!
//! Shards: the modules are split over the `SHARD_ENTRIES` test targets, one rustc process each, so no single compile has to
//! hold the whole suite in memory. A module's shard is a hash of its name (`shard_of`), so adding or removing a file never
//! moves another module. Run every shard with `cargo test --release --no-fail-fast --test 'all*'`; one shard is
//! `--test all_2`.

use std::fs;
use std::path::Path;

/// The shard entry points, one `[[test]]` target each (Cargo.toml declares exactly these, at `tests/NAME.rs`). Shard 0
/// keeps the historical name `all`. No other test target's name starts with `all`, so `--test 'all*'` selects the shards.
pub const SHARD_ENTRIES: [&str; 4] = ["all", "all_1", "all_2", "all_3"];
/// Modules whose shard is fixed rather than hashed: `(module, shard)`. CI filters `--test all multi_target_tests`.
/// `scratch_leaves_nothing_test` and `tmp_hygiene_test` re-run their own binary on other modules' tests, so those
/// modules share their shard (tests/shard_filter_references_test.rs fails on a child filter in another shard).
pub const PINNED: [(&str, usize); 9] = [
    ("multi_target_tests", 0),
    ("scratch_leaves_nothing_test", 3),
    ("tmp_hygiene_test", 3),
    ("cargo_cache_active_test", 3),
    ("toolchain_stale_test", 3),
    ("stdin_modes_test", 3),
    ("lint_modes_agree_test", 3),
    ("interpolation_nested_quotes_test", 3),
    ("backend_conformance_test", 3),
];
/// Directories holding helpers/data, not tests.
pub const NON_TEST_DIRS: [&str; 2] = ["common", "fixtures"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestModule {
    /// Rust module name inside the generated list.
    pub name: String,
    /// Path relative to the tests directory, `/`-separated.
    pub rel_path: String,
}

/// The shard (index into `SHARD_ENTRIES`) that holds module `name`: a pinned shard, else FNV-1a (32 bit) of the name.
pub fn shard_of(name: &str) -> usize {
    if let Some((_, shard)) = PINNED.iter().find(|(pinned, _)| *pinned == name) {
        return *shard;
    }
    let mut hash: u32 = 0x811c_9dc5;
    for byte in name.bytes() {
        hash ^= u32::from(byte);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    hash as usize % SHARD_ENTRIES.len()
}

/// The file build.rs writes into `OUT_DIR` for shard `shard`, which its entry point `include!`s.
pub fn generated_file_name(shard: usize) -> String {
    format!("{}_tests_generated.rs", SHARD_ENTRIES[shard])
}

pub fn discover_test_modules(tests_dir: &Path) -> Result<Vec<TestModule>, String> {
    let mut modules = Vec::new();
    walk(tests_dir, "", &mut modules)?;
    modules.sort_by(|a, b| a.name.cmp(&b.name).then(a.rel_path.cmp(&b.rel_path)));
    for pair in modules.windows(2) {
        if pair[0].name == pair[1].name {
            return Err(format!(
                "test module name `{}` is produced by both `{}` and `{}`; rename one of them",
                pair[0].name, pair[0].rel_path, pair[1].rel_path
            ));
        }
    }
    Ok(modules)
}

fn walk(dir: &Path, rel: &str, out: &mut Vec<TestModule>) -> Result<(), String> {
    let entries = fs::read_dir(dir).map_err(|e| format!("read {}: {e}", dir.display()))?;
    for entry in entries.flatten() {
        let path = entry.path();
        let file_name = entry.file_name().to_string_lossy().to_string();
        let rel_path = if rel.is_empty() { file_name.clone() } else { format!("{rel}/{file_name}") };
        if path.is_dir() {
            if file_name.starts_with('.') || NON_TEST_DIRS.contains(&file_name.as_str()) {
                continue;
            }
            walk(&path, &rel_path, out)?;
        } else if let Some(module) = module_for_file(&path, &rel_path, rel.is_empty()) {
            out.push(module);
        }
    }
    Ok(())
}

fn module_for_file(path: &Path, rel_path: &str, top_level: bool) -> Option<TestModule> {
    let stem = rel_path.strip_suffix(".rs")?;
    if rel_path.ends_with(".expected.rs") {
        return None;
    }
    if top_level {
        if SHARD_ENTRIES.contains(&stem) {
            return None;
        }
        return Some(TestModule { name: stem.to_string(), rel_path: rel_path.to_string() });
    }
    let source = fs::read_to_string(path).ok()?;
    if !source.contains("#[test]") {
        return None; // helper module pulled in explicitly via #[path]
    }
    let name: String = stem
        .split('/')
        .collect::<Vec<_>>()
        .join("__")
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { '_' })
        .collect();
    Some(TestModule { name, rel_path: rel_path.to_string() })
}
