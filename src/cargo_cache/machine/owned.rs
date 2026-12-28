//! What wj owns inside a cache root, and how it is removed.
//!
//! Only names wj itself writes are ever deleted: its stores (`analysis`, `host`, `run`, ...), the entries of
//! `test-scratch`, one-off directories (`histscrub*`, or any directory carrying the wj marker) and the cargo trees
//! under `cargo-target` that carry the marker. Everything else in a root (a compiler's own `cargo-target/debug`, a
//! directory somebody else put there) is reported and never touched.
//!
//! Removal is a rename into `<root>/.wj-trash` (the same volume, so one atomic step) followed by the delete. A process
//! that dies between the two leaves a whole item in the trash and nothing half-deleted in the cache; the next GC
//! empties the trash.

use super::super::{active, dir_size, evict};
use super::lease;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

pub const TRASH: &str = ".wj-trash";
/// Written by wj at the top of a cache root it owns. Without it nothing in the root is deleted.
pub const ROOT_MARKER: &str = ".wj-root";
/// The index's own directory inside the default root: never part of a root's content.
const INDEX_DIR: &str = "machine";
const TEST_SCRATCH: &str = "test-scratch";
const CARGO_TARGET: &str = "cargo-target";

/// The stores and files wj writes at the top of a root.
const STORES: [&str; 15] = [
    "analysis",
    "embedded",
    "host",
    "meta",
    "path-deps",
    "registry",
    "run",
    "runs",
    "speculative",
    "speculative.pid",
    "toolchain",
    "verdicts",
    "env.sh",
    "env.ps1",
    ".last_reclaim",
];

/// Name prefixes of one-off directories that tools leave at the top of a root.
const ONE_OFF_PREFIXES: [&str; 1] = ["histscrub"];

/// Is `path` a real directory (not a link to one)? Nothing is ever listed, sized or removed through a link.
fn is_real_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.is_dir())
}

/// The entries of the directory `dir`. A `dir` that is a symbolic link has none: what it points at belongs to
/// somebody else, wherever it is.
fn children(dir: &Path) -> Vec<PathBuf> {
    if !is_real_dir(dir) {
        return Vec::new();
    }
    let Ok(rd) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut all: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    all.sort();
    all
}

fn name_of(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn is_reserved(name: &str) -> bool {
    name == INDEX_DIR
        || name == TRASH
        || name == ROOT_MARKER
        || Some(name) == lease::dir(Path::new("")).to_str()
}

/// Is `root` marked as a cache root wj owns ([`ROOT_MARKER`])? Only a marked root has content wj may delete.
pub fn is_claimed(root: &Path) -> bool {
    fs::symlink_metadata(root.join(ROOT_MARKER)).is_ok_and(|m| m.is_file())
}

fn mark_root(root: &Path) -> bool {
    is_claimed(root)
        || fs::write(
            root.join(ROOT_MARKER),
            b"wj created this cache root and may delete what it wrote here (see src/cargo_cache/MODULE.md)\n",
        )
        .is_ok()
}

/// A cargo tree under `cargo-target` that wj created and marked: the one thing only wj puts in a directory.
fn has_marked_cargo_tree(root: &Path) -> bool {
    !cargo_trees(root).is_empty()
}

/// Mark `root` as wj's when wj can know it is, at the start of a command that uses it: wj creates it now (it does
/// not exist, or is empty), it is wj's own directory in the platform cache (`own`), or it already holds a cargo
/// tree wj marked. Any other directory that `WJ_CARGO_TARGET_ROOT` names (a shared cache directory, a workspace) is
/// used but never marked, and so never collected: names such as `run` or `meta` in it prove nothing.
pub fn claim(root: &Path, own: bool) -> bool {
    if is_claimed(root) {
        return true;
    }
    let absent = fs::symlink_metadata(root).is_err();
    if absent && fs::create_dir_all(root).is_err() {
        return false;
    }
    if !is_real_dir(root) {
        return false;
    }
    let empty = fs::read_dir(root).is_ok_and(|mut rd| rd.next().is_none());
    (empty || own || has_marked_cargo_tree(root)) && mark_root(root)
}

/// The proof `wj cache gc --adopt` asks of an unmarked directory: a cargo tree carrying wj's marker, or the
/// `.last_reclaim` stamp every build through wj writes at the top of its cache root. On proof the root is marked.
pub fn adopt(root: &Path) -> bool {
    let stamp = fs::symlink_metadata(root.join(".last_reclaim")).is_ok_and(|m| m.is_file());
    is_real_dir(root)
        && (is_claimed(root) || ((stamp || has_marked_cargo_tree(root)) && mark_root(root)))
}

fn is_one_off(path: &Path) -> bool {
    let name = name_of(path);
    is_real_dir(path)
        && (ONE_OFF_PREFIXES.iter().any(|p| name.starts_with(p)) || evict::is_marked(path))
}

/// The entries of `test-scratch`: per-purpose scratch (often a whole cargo target each).
pub fn test_scratch(root: &Path) -> Vec<PathBuf> {
    children(&root.join(TEST_SCRATCH))
}

/// One-off directories at the top of `root`.
pub fn one_offs(root: &Path) -> Vec<PathBuf> {
    children(root)
        .into_iter()
        .filter(|p| {
            !is_reserved(&name_of(p)) && !STORES.contains(&name_of(p).as_str()) && is_one_off(p)
        })
        .collect()
}

/// The cargo trees wj created under `cargo-target` (`shared`, `verify`): the marked ones.
pub fn cargo_trees(root: &Path) -> Vec<PathBuf> {
    children(&root.join(CARGO_TARGET))
        .into_iter()
        .filter(|p| is_real_dir(p) && evict::is_marked(p))
        .collect()
}

/// The stores that exist at the top of `root`.
pub fn stores(root: &Path) -> Vec<PathBuf> {
    STORES
        .iter()
        .map(|s| root.join(s))
        .filter(|p| fs::symlink_metadata(p).is_ok())
        .collect()
}

/// Everything wj owns in `root`, scratch first: the order a root over budget is trimmed in. Nothing in a root
/// without the root marker.
pub fn owned(root: &Path) -> Vec<PathBuf> {
    if !is_claimed(root) {
        return Vec::new();
    }
    let mut all = test_scratch(root);
    all.extend(one_offs(root));
    all.extend(stores(root));
    all.extend(cargo_trees(root));
    all
}

/// What sits in `root` that wj does not own: reported, never deleted.
pub fn unmanaged(root: &Path) -> Vec<PathBuf> {
    if !is_claimed(root) {
        // an unmarked root is reported whole
        return children(root)
            .into_iter()
            .filter(|p| !is_reserved(&name_of(p)))
            .collect();
    }
    let mut out = Vec::new();
    for p in children(root) {
        let name = name_of(&p);
        if name == CARGO_TARGET {
            out.extend(
                children(&p)
                    .into_iter()
                    .filter(|c| !(is_real_dir(c) && evict::is_marked(c))),
            );
        } else if !is_reserved(&name)
            && name != TEST_SCRATCH
            && !STORES.contains(&name.as_str())
            && !is_one_off(&p)
        {
            out.push(p);
        }
    }
    out
}

pub fn size_of(path: &Path) -> u64 {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => dir_size(path),
        Ok(m) => m.len(),
        Err(_) => 0,
    }
}

/// When something was last written under `path` (asked of scratch and one-off directories).
pub fn idle_since(path: &Path) -> Option<SystemTime> {
    active::newest_mtime(path).or_else(|| fs::metadata(path).and_then(|m| m.modified()).ok())
}

/// Did some cargo write into the cargo tree at `tree` within [`active::RECENT`] of `now`? A plain `cargo build` with
/// the shared `CARGO_TARGET_DIR` holds no lease and no lock; the times of its output directories are all that shows it.
pub fn recently_written(tree: &Path, now: SystemTime) -> bool {
    let recent = |p: &Path| {
        fs::metadata(p)
            .and_then(|m| m.modified())
            .ok()
            .is_some_and(|t| {
                now.duration_since(t)
                    .map_or(true, |age| age < active::RECENT)
            })
    };
    // profile directories sit directly in the tree or one level down (a target triple)
    let level1: Vec<PathBuf> = children(tree).into_iter().filter(|p| p.is_dir()).collect();
    let level2: Vec<PathBuf> = level1
        .iter()
        .flat_map(|p| children(p))
        .filter(|p| p.is_dir())
        .collect();
    level1.iter().chain(&level2).any(|profile| {
        ["deps", "build", ".fingerprint", "incremental"]
            .iter()
            .any(|d| recent(&profile.join(d)))
    })
}

/// When `root` was last used, as its own files tell it: the time of the `.last_reclaim` stamp, which every build
/// through `wj` renews, and without one the newest of the times of its top-level entries and of its cargo trees'
/// directories. For a root that existed before the index did and is registered after the fact.
pub fn last_activity(root: &Path) -> Option<SystemTime> {
    let time = |p: &Path| fs::metadata(p).and_then(|m| m.modified()).ok();
    if let Some(stamp) = time(&root.join(".last_reclaim")) {
        return Some(stamp);
    }
    let trees = children(&root.join(CARGO_TARGET));
    let inside_trees = trees.iter().flat_map(|t| children(t));
    children(root)
        .into_iter()
        .chain(trees.iter().cloned())
        .chain(inside_trees)
        .filter_map(|p| time(&p))
        .max()
}

/// The `test-scratch` entries of `root` that something wrote to within [`active::RECENT`] of `now`: a test suite is
/// using them, whether or not any `wj` process is running at this moment.
pub fn recent_scratch(root: &Path, now: SystemTime) -> Vec<PathBuf> {
    let recent = |p: &PathBuf| {
        idle_since(p).is_some_and(|t| {
            now.duration_since(t)
                .map_or(true, |age| age < active::RECENT)
        })
    };
    test_scratch(root).into_iter().filter(recent).collect()
}

fn delete(path: &Path) -> bool {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => fs::remove_dir_all(path).is_ok(),
        Ok(_) => fs::remove_file(path).is_ok(),
        Err(_) => true,
    }
}

/// Step one of a removal: move `path` (something directly or deeper inside `root`) into the root's trash.
pub fn stage(root: &Path, path: &Path) -> std::io::Result<PathBuf> {
    let trash = root.join(TRASH);
    fs::create_dir_all(&trash)?;
    let name = name_of(path);
    let to = (0u32..)
        .map(|n| trash.join(format!("{n}-{name}")))
        .find(|p| fs::symlink_metadata(p).is_err())
        .expect("an unused trash name");
    fs::rename(path, &to)?;
    Ok(to)
}

/// Step two, and the repair after a crash between the steps: delete whatever the trash of `root` holds.
pub fn empty_trash(root: &Path) -> u64 {
    let trash = root.join(TRASH);
    let mut freed = 0;
    for item in children(&trash) {
        let size = size_of(&item);
        if delete(&item) {
            freed += size;
        }
    }
    let _ = fs::remove_dir(&trash);
    freed
}

/// Delete one staged item (step two for it). `false` when it could not be deleted; the next GC tries again.
pub fn delete_staged(root: &Path, staged: &Path) -> bool {
    let done = delete(staged);
    let _ = fs::remove_dir(root.join(TRASH));
    done
}

/// After a root's content is gone: remove the now-empty containers, and the root itself when nothing but wj's own
/// marker is left in it. Each directory is removed only when empty, so anything wj does not own keeps its place,
/// and a lease taken meanwhile keeps the root.
pub fn remove_empty_shell(root: &Path) {
    for dir in [
        root.join(TEST_SCRATCH),
        root.join(CARGO_TARGET),
        root.join(TRASH),
    ] {
        let _ = fs::remove_dir(dir);
    }
    lease::remove_empty_dir(root);
    if children(root).iter().all(|p| name_of(p) == ROOT_MARKER) {
        let _ = fs::remove_file(root.join(ROOT_MARKER));
        if fs::remove_dir(root).is_err() && is_real_dir(root) {
            // somebody put something in at this moment: the root lives on, so it keeps its marker
            mark_root(root);
        }
    }
}
