//! The machine-wide GC: one pass over every registered root, under one lock.
//!
//! 1. Repair: empty each root's trash (a GC that died between rename and delete), drop dead leases, forget roots
//!    whose directory has been gone for a day.
//! 2. Age: a root no `wj` used for [`ROOT_TTL`] is removed whole; in a root still in use, `test-scratch` entries idle
//!    for [`SCRATCH_TTL`] and one-off directories idle for [`ONE_OFF_TTL`] go.
//! 3. Budget: the sizes of all remaining roots are summed; while the sum is over the budget, the least recently used
//!    root is removed whole, and the last one needed is trimmed (scratch, then whole cargo units, then stores).
//!
//! A root with a live build lease, a held tree lock or cargo output written within the hour is never touched.

use super::super::{active, evict, PruneReport};
use super::{index, lease, owned};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// A root no `wj` invocation used for this long is removed whole.
pub const ROOT_TTL: Duration = Duration::from_secs(7 * 24 * 60 * 60);
/// A `test-scratch` entry nothing wrote to for this long is removed (a failed run's scratch stays inspectable that long).
pub const SCRATCH_TTL: Duration = Duration::from_secs(24 * 60 * 60);
/// A one-off directory (`histscrub*`, a marked directory at the top of a root) idle for this long is removed.
pub const ONE_OFF_TTL: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// The entry of a root whose directory does not exist is dropped after this long.
pub const MISSING_TTL: Duration = Duration::from_secs(24 * 60 * 60);

pub struct GcOptions<'a> {
    /// The index directory (`compiler_config::machine_cache_dir()`).
    pub home: &'a Path,
    pub now: SystemTime,
    /// Ceiling for all roots together, in bytes.
    pub budget: u64,
    /// Decide and report, delete nothing and write nothing.
    pub dry_run: bool,
}

#[derive(Debug, Default)]
pub struct GcReport {
    /// Registered roots that still exist.
    pub roots: usize,
    /// All roots together before and after this pass.
    pub total_before: u64,
    pub total_after: u64,
    pub freed: u64,
    /// Roots removed whole (unused for [`ROOT_TTL`], or least recently used over budget).
    pub removed_roots: Vec<PathBuf>,
    /// Roots that lost part of their content to the budget.
    pub trimmed_roots: Vec<PathBuf>,
    /// Roots left alone because a build is using them.
    pub in_use: Vec<PathBuf>,
    pub messages: Vec<String>,
}

impl GcReport {
    /// The one line a GC logs.
    pub fn line(&self, budget: u64) -> String {
        format!(
            "gc: roots={} total={} budget={} freed={} removed_roots={} trimmed_roots={} in_use={}",
            self.roots,
            self.total_after,
            budget,
            self.freed,
            self.removed_roots.len(),
            self.trimmed_roots.len(),
            self.in_use.len()
        )
    }
}

#[derive(Debug)]
pub enum Gc {
    Ran(GcReport),
    /// Another process is collecting right now.
    Busy,
    /// The automatic GC already ran within the day.
    NotDue,
}

/// Collect now (`wj cache gc`).
pub fn gc(opts: &GcOptions) -> Gc {
    let Some(_turn) = index::try_lock(opts.home) else {
        return Gc::Busy;
    };
    Gc::Ran(collect(opts))
}

/// Collect if no GC started within the day (the automatic GC every `wj` invocation may start).
pub fn daily(opts: &GcOptions) -> Gc {
    let Some(_turn) = index::try_lock(opts.home) else {
        return Gc::Busy;
    };
    if !index::gc_due(opts.home, opts.now) {
        return Gc::NotDue;
    }
    Gc::Ran(collect(opts))
}

struct Root {
    entry: index::RootEntry,
    in_use: bool,
    bytes: u64,
}

struct Pass<'a> {
    opts: &'a GcOptions<'a>,
    /// Every registered root: content of one root that holds another root belongs to the inner one.
    all: Vec<PathBuf>,
    report: GcReport,
}

fn age(now: SystemTime, then: Option<SystemTime>) -> Duration {
    then.and_then(|t| now.duration_since(t).ok())
        .unwrap_or_default()
}

/// Is a build using `root`? A live lease, a held tree lock, or cargo output written within the hour.
pub fn in_use(root: &Path, now: SystemTime) -> bool {
    lease::live(root, now)
        || active::held(&root.join("cargo-target"))
        || owned::cargo_trees(root)
            .iter()
            .any(|t| owned::recently_written(t, now))
}

impl Pass<'_> {
    /// What `root` owns, without the parts that are (or hold) another registered root.
    fn owned(&self, root: &Path) -> Vec<PathBuf> {
        owned::owned(root)
            .into_iter()
            .filter(|p| !self.all.iter().any(|r| r != root && r.starts_with(p)))
            .collect()
    }

    fn remove(&mut self, root: &Path, path: &Path) -> u64 {
        let freed = if self.opts.dry_run {
            owned::size_of(path)
        } else {
            owned::remove(root, path)
        };
        self.report.freed += freed;
        freed
    }

    fn remove_root(&mut self, root: &Root) -> u64 {
        let path = &root.entry.path;
        let freed: u64 = self.owned(path).iter().map(|p| self.remove(path, p)).sum();
        if !self.opts.dry_run {
            owned::remove_empty_shell(path);
            index::forget(self.opts.home, path);
        }
        self.report.removed_roots.push(path.clone());
        freed
    }

    /// Scratch and one-off directories of a root in use that nothing wrote to for their time to live.
    fn expire(&mut self, root: &Path) {
        let now = self.opts.now;
        let own = self.owned(root);
        let expired = |paths: Vec<PathBuf>, ttl: Duration| {
            paths
                .into_iter()
                .filter(move |p| age(now, owned::idle_since(p)) > ttl)
        };
        let gone: Vec<PathBuf> = expired(owned::test_scratch(root), SCRATCH_TTL)
            .chain(expired(owned::one_offs(root), ONE_OFF_TTL))
            .filter(|p| own.contains(p))
            .collect();
        for p in gone {
            self.remove(root, &p);
        }
    }

    /// Free about `need` bytes from a root that stays: scratch first, then whole cargo units, then stores.
    fn trim(&mut self, root: &Root, need: u64) -> u64 {
        let path = &root.entry.path;
        let own = self.owned(path);
        let trees = owned::cargo_trees(path);
        let mut freed = 0;
        for p in own.iter().filter(|p| !trees.contains(p)) {
            if freed >= need {
                break;
            }
            // scratch goes before the stores: `owned` lists it first; stores wait for the cargo units below
            if owned::stores(path).contains(p) {
                continue;
            }
            freed += self.remove(path, p);
        }
        for tree in own.iter().filter(|p| trees.contains(p)) {
            if freed >= need {
                break;
            }
            freed += self.evict_units(tree, need - freed);
        }
        for p in own.iter().filter(|p| owned::stores(path).contains(p)) {
            if freed >= need {
                break;
            }
            freed += self.remove(path, p);
        }
        self.report.trimmed_roots.push(path.clone());
        freed
    }

    /// Evict whole cargo units from `tree`, least recently used first, until about `need` bytes are free.
    fn evict_units(&mut self, tree: &Path, need: u64) -> u64 {
        let size = owned::size_of(tree);
        if self.opts.dry_run {
            let freed = need.min(size);
            self.report.freed += freed;
            return freed;
        }
        let mut units = PruneReport::default();
        let freed = evict::enforce_size_budget(tree, size.saturating_sub(need), &mut units);
        self.report.messages.append(&mut units.messages);
        self.report.freed += freed;
        freed
    }

    /// Steps 1 and 2 for one registered root; `Some` when the root remains.
    fn visit(&mut self, entry: index::RootEntry) -> Option<Root> {
        let (now, dry) = (self.opts.now, self.opts.dry_run);
        if !entry.path.is_dir() {
            // a root registers before its first command creates it: only an entry that stayed without a directory goes
            if !dry && age(now, Some(index::at(entry.last_use))) > MISSING_TTL {
                index::forget(self.opts.home, &entry.path);
            }
            return None;
        }
        if !dry {
            self.report.freed += owned::empty_trash(&entry.path);
            lease::sweep_stale(&entry.path, now);
        }
        let root = Root {
            in_use: in_use(&entry.path, now),
            entry,
            bytes: 0,
        };
        let unused = age(now, Some(index::at(root.entry.last_use))) > ROOT_TTL;
        if root.in_use {
            return Some(root);
        }
        if unused {
            self.remove_root(&root);
            return None;
        }
        self.expire(&root.entry.path);
        Some(root)
    }
}

fn collect(opts: &GcOptions) -> GcReport {
    let entries = index::entries(opts.home);
    let mut pass = Pass {
        opts,
        all: entries.iter().map(|e| e.path.clone()).collect(),
        report: GcReport::default(),
    };
    if !opts.dry_run {
        index::stamp(opts.home, opts.now);
        index::sweep_dead_writers(opts.home, opts.now);
    }
    let mut roots: Vec<Root> = entries.into_iter().filter_map(|e| pass.visit(e)).collect();
    for root in &mut roots {
        root.bytes = pass
            .owned(&root.entry.path)
            .iter()
            .map(|p| owned::size_of(p))
            .sum();
    }
    // the budget is for the machine: every root's size counts against the one ceiling
    let total: u64 = roots.iter().map(|r| r.bytes).sum();
    pass.report.total_before = total + pass.report.freed;
    let mut excess = total.saturating_sub(opts.budget);
    // `index::entries` is least recently used first, and `visit` keeps the order
    for root in &mut roots {
        if root.in_use {
            pass.report.in_use.push(root.entry.path.clone());
            continue;
        }
        if excess == 0 {
            continue;
        }
        let freed = if root.bytes <= excess {
            pass.remove_root(root)
        } else {
            pass.trim(root, excess)
        };
        excess = excess.saturating_sub(freed);
        root.bytes = root.bytes.saturating_sub(freed);
    }
    finish(pass, roots, excess)
}

fn finish(mut pass: Pass, roots: Vec<Root>, excess: u64) -> GcReport {
    let opts = pass.opts;
    let removed = pass.report.removed_roots.clone();
    let kept: Vec<&Root> = roots
        .iter()
        .filter(|r| !removed.contains(&r.entry.path))
        .collect();
    pass.report.roots = kept.len();
    pass.report.total_after = kept.iter().map(|r| r.bytes).sum();
    if excess > 0 {
        pass.report.messages.push(format!(
            "still {} over the budget: the rest is in use by running builds",
            super::super::format_size(excess)
        ));
    }
    if !opts.dry_run {
        for r in kept {
            index::write_entry(
                opts.home,
                &index::RootEntry {
                    bytes: r.bytes,
                    ..r.entry.clone()
                },
            );
        }
        index::log_line(
            opts.home,
            &format!(
                "{} {}",
                index::secs(opts.now),
                pass.report.line(opts.budget)
            ),
        );
    }
    pass.report
}
