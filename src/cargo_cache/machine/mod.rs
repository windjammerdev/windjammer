//! One budget for every cache root on the machine.
//!
//! `WJ_CARGO_TARGET_ROOT` gives each checkout or CI lane a cache root of its own, and a budget per root bounds
//! nothing: a hundred roots are a hundred budgets. So every root registers in one index (`index`, under the platform
//! cache directory), builds lease the root they use (`lease`), and one GC (`gc`) ages and evicts across all of them
//! against a single ceiling: the smaller of 10% of the disk and 50 GiB unless `[cache] max_gib` in the user's
//! `~/.wj/config.toml` says otherwise. `owned` defines what in a root wj may delete and how (rename, then delete).

pub mod gc;
pub mod index;
pub mod lease;
pub mod owned;

pub use gc::{daily, gc, Gc, GcOptions, GcReport};
pub use index::{gc_due, register, RootEntry};
pub use lease::Lease;

use std::path::{Path, PathBuf};
use std::time::SystemTime;

const GIB: u64 = 1_073_741_824;
/// The default budget never exceeds this.
pub const DEFAULT_BUDGET_MAX_BYTES: u64 = 50 * GIB;
/// The default budget is this share of the disk when that is smaller.
pub const DEFAULT_BUDGET_DISK_DIVISOR: u64 = 10;
/// `wj cache status` and `wj cache gc` warn below this much free disk.
pub const LOW_FREE_BYTES: u64 = 50 * GIB;

/// The wall clock, for the drivers that start a GC or register a root (the one read `entries` owns).
pub fn now() -> SystemTime {
    super::entries::wall_now()
}

/// The budget for all roots together: `configured_gib` (`[cache] max_gib`), else the smaller of a tenth of the disk
/// and 50 GiB (50 GiB when the disk's size is unknown).
pub fn budget_bytes(configured_gib: Option<u64>, disk_total_bytes: Option<u64>) -> u64 {
    match configured_gib {
        Some(gib) => gib.saturating_mul(GIB),
        None => disk_total_bytes.map_or(DEFAULT_BUDGET_MAX_BYTES, |t| {
            DEFAULT_BUDGET_MAX_BYTES.min(t / DEFAULT_BUDGET_DISK_DIVISOR)
        }),
    }
}

/// The one-line warning for a disk with less than [`LOW_FREE_BYTES`] free.
pub fn low_disk_warning(free_bytes: Option<u64>) -> Option<String> {
    let free = free_bytes.filter(|f| *f < LOW_FREE_BYTES)?;
    Some(format!(
        "warning: only {} free on the disk holding the wj cache (less than {}); `wj cache gc` reclaims what the budget allows",
        super::format_size(free),
        super::format_size(LOW_FREE_BYTES)
    ))
}

/// Lease `root` for a build that is about to run in it (see `lease`).
pub fn lease_root(root: &Path) -> Option<Lease> {
    lease::acquire(&index::root_key(root))
}

/// Register `root`, a cache root from before the index existed (or one no `wj` will use again), so the GC covers
/// it. It must prove it is wj's (`owned::adopt`: the root marker, or a sign that wj built in it together with a
/// top level that holds nothing but what wj writes); names such as `run` or `meta` alone prove nothing. Its last
/// use is what its own files show, never later than `now`. `Err` when it is not a directory or has no proof;
/// `Ok(false)` when it was registered already.
pub fn adopt(home: &Path, root: &Path, now: SystemTime) -> Result<bool, String> {
    if !root.is_dir() {
        return Err(format!("{} is not a directory", root.display()));
    }
    owned::adopt(root)
        .map_err(|why| format!("{} is not a wj cache root: {why}", root.display()))?;
    let last_use = owned::last_activity(root).map_or(now, |t| t.min(now));
    Ok(index::adopt(home, root, last_use))
}

/// At the start of a command: mark the cache root `root` as wj's when wj can know it is (`owned::claim`: wj
/// creates it, finds it empty, or it is the directory `home` lives in, wj's own), record its use, and lease it for
/// the command (see `lease`).
pub fn enter_root(home: &Path, root: &Path, now: SystemTime) -> Option<Lease> {
    let own = home
        .parent()
        .is_some_and(|p| index::root_key(p) == index::root_key(root));
    owned::claim(root, own);
    register(home, root, now);
    lease_root(root)
}

#[derive(Debug, Clone)]
pub struct RootStatus {
    pub path: PathBuf,
    pub last_use: SystemTime,
    /// What wj owns in the root (counted against the budget): without the root marker, the cargo trees wj marked.
    pub bytes: u64,
    /// What else sits in the root (a compiler's own `cargo-target/debug`, ...): reported, never deleted.
    pub unmanaged_bytes: u64,
    /// Does the root carry wj's root marker? Without it everything but the cargo trees wj marked is unmanaged.
    pub marked: bool,
    pub in_use: bool,
}

#[derive(Debug, Clone)]
pub struct MachineStatus {
    /// Least recently used first.
    pub roots: Vec<RootStatus>,
    pub total_bytes: u64,
}

/// Measure every registered root (reads only; a root whose directory is gone is left out).
pub fn status(home: &Path, now: SystemTime) -> MachineStatus {
    let entries = index::entries(home);
    let all: Vec<PathBuf> = entries.iter().map(|e| e.path.clone()).collect();
    let size = |paths: Vec<PathBuf>, root: &Path| -> u64 {
        // content that is (or holds) another registered root is that root's
        paths
            .iter()
            .filter(|p| !all.iter().any(|r| r != root && r.starts_with(p)))
            .map(|p| owned::size_of(p))
            .sum()
    };
    let roots: Vec<RootStatus> = entries
        .iter()
        .filter(|e| e.path.is_dir())
        .map(|e| RootStatus {
            path: e.path.clone(),
            last_use: index::at(e.last_use),
            bytes: size(owned::owned(&e.path), &e.path),
            unmanaged_bytes: size(owned::unmanaged(&e.path), &e.path),
            in_use: gc::in_use(&e.path, now),
            marked: owned::is_claimed(&e.path),
        })
        .collect();
    MachineStatus {
        total_bytes: roots.iter().map(|r| r.bytes).sum(),
        roots,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_budget_is_the_smaller_of_a_tenth_of_the_disk_and_50_gib() {
        assert_eq!(budget_bytes(None, Some(2000 * GIB)), 50 * GIB);
        assert_eq!(budget_bytes(None, Some(200 * GIB)), 20 * GIB);
        assert_eq!(budget_bytes(None, None), 50 * GIB);
        assert_eq!(
            budget_bytes(Some(7), Some(2000 * GIB)),
            7 * GIB,
            "the configured ceiling replaces the default"
        );
    }

    #[test]
    fn the_low_disk_warning_is_one_line_below_50_gib_free() {
        assert!(low_disk_warning(Some(60 * GIB)).is_none());
        assert!(low_disk_warning(None).is_none());
        let w = low_disk_warning(Some(3 * GIB)).unwrap();
        assert_eq!(w.lines().count(), 1);
        assert!(w.contains("3.0 GiB"), "{w}");
    }
}
