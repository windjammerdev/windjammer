//! The machine-wide GC: one pass over every registered root, under one lock.
//!
//! 1. Repair: empty each root's trash (a GC that died between rename and delete), drop dead leases, forget roots
//!    whose directory has been gone for a day.
//! 2. Age: a root no `wj` used for [`ROOT_TTL`] is removed whole; in a root still in use, `test-scratch` entries idle
//!    for [`SCRATCH_TTL`] and one-off directories idle for [`ONE_OFF_TTL`] go.
//! 3. Budget: the sizes of all remaining roots are summed; while the sum is over the budget, the least recently used
//!    root is removed whole, and the last one needed is trimmed (scratch, then whole cargo units, then stores).
//!
//! Only a root carrying wj's root marker is collected whole. Any other registered directory (one wj was pointed at
//! and built in) is reported, and of it only the cargo trees wj marked are counted, aged and evicted; the rest of
//! it, under whatever names, is left as it is.
//! A root with a live lease, a held tree lock, or cargo output or test scratch written within the hour is never
//! touched, and that is decided when the GC acts, not when it first looks: it takes the root's lock exclusively
//! (`lease::quiesce`), looks again, moves what goes into the root's trash, releases the lock, and only then deletes.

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
    /// Free bytes on the disk as the driver measured them, for the log line (`None`: not measured).
    pub free_bytes: Option<u64>,
    /// Test seam: runs after every root was looked at and sized, before the budget is enforced (the window in which
    /// a command may start in a root the GC is about to evict).
    pub before_budget: Option<&'a dyn Fn()>,
}

impl<'a> GcOptions<'a> {
    pub fn new(home: &'a Path, now: SystemTime, budget: u64) -> Self {
        GcOptions {
            home,
            now,
            budget,
            dry_run: false,
            free_bytes: None,
            before_budget: None,
        }
    }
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
    /// Registered directories without wj's root marker: reported, and only the cargo trees wj marked in them go.
    pub unmarked: Vec<PathBuf>,
    pub messages: Vec<String>,
}

impl GcReport {
    /// The one line a GC logs.
    pub fn line(&self, budget: u64, free_bytes: Option<u64>) -> String {
        let free = match free_bytes {
            Some(f) if f < super::LOW_FREE_BYTES => format!(" free={f} warning=low-disk"),
            Some(f) => format!(" free={f}"),
            None => String::new(),
        };
        format!(
            "gc: roots={} total={} budget={} freed={} removed_roots={} trimmed_roots={} in_use={} unmarked={}{free}",
            self.roots,
            self.total_after,
            budget,
            self.freed,
            self.removed_roots.len(),
            self.trimmed_roots.len(),
            self.in_use.len(),
            self.unmarked.len()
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
    /// Moved into a root's trash under the root's lock, deleted once the lock is released: `(root, staged item)`.
    staged: Vec<(PathBuf, PathBuf)>,
    report: GcReport,
}

fn age(now: SystemTime, then: Option<SystemTime>) -> Duration {
    then.and_then(|t| now.duration_since(t).ok())
        .unwrap_or_default()
}

/// Signs of use that no lease shows: a held tree lock, cargo output written within the hour (a plain `cargo` with
/// the shared target directory), or test scratch written within the hour (a test suite between two commands).
fn written_to(root: &Path, now: SystemTime) -> bool {
    active::held(&root.join("cargo-target"))
        || owned::cargo_trees(root)
            .iter()
            .any(|t| owned::recently_written(t, now))
        || !owned::recent_scratch(root, now).is_empty()
}

/// Is `root` in use at `now`? A lease (heartbeat or root lock), or one of the signs of [`written_to`]. Looks only.
pub fn in_use(root: &Path, now: SystemTime) -> bool {
    lease::busy(root, now) || written_to(root, now)
}

impl Pass<'_> {
    /// What `root` owns, without the parts that are (or hold) another registered root.
    fn owned(&self, root: &Path) -> Vec<PathBuf> {
        owned::owned(root)
            .into_iter()
            .filter(|p| !self.all.iter().any(|r| r != root && r.starts_with(p)))
            .collect()
    }

    fn note_in_use(&mut self, root: &Path) {
        if !self.report.in_use.iter().any(|p| p == root) {
            self.report.in_use.push(root.to_path_buf());
        }
    }

    /// Take `root` for one removal: `None` (and the root is noted as in use) when anything uses it now. The look
    /// happens with the root's lock held, so a command that starts after it waits until the hold is dropped. A dry
    /// run only looks.
    fn take(&mut self, root: &Path) -> Option<Option<lease::Quiet>> {
        let now = self.opts.now;
        let hold = if self.opts.dry_run {
            (!lease::busy(root, now)).then_some(None)
        } else {
            lease::quiesce(root, now).map(Some)
        };
        match hold {
            Some(hold) if !written_to(root, now) => Some(hold),
            _ => {
                self.note_in_use(root);
                None
            }
        }
    }

    /// Move `path` out of `root` (step one; call with the root taken). Returns the bytes that will be free.
    fn remove(&mut self, root: &Path, path: &Path) -> u64 {
        let size = owned::size_of(path);
        let freed = if self.opts.dry_run {
            size
        } else {
            match owned::stage(root, path) {
                Ok(staged) => {
                    self.staged.push((root.to_path_buf(), staged));
                    size
                }
                Err(_) => 0,
            }
        };
        self.report.freed += freed;
        freed
    }

    /// Delete what was moved out (step two; call with no root taken: deleting takes long, and nothing waits for it).
    fn settle(&mut self) {
        for (root, staged) in std::mem::take(&mut self.staged) {
            owned::delete_staged(&root, &staged);
        }
    }

    /// Remove everything wj owns in `root`. `None` when the root is in use. A directory without wj's root marker
    /// only loses the cargo trees wj marked: it stays, and stays registered.
    fn remove_root(&mut self, path: &Path) -> Option<u64> {
        let hold = self.take(path)?;
        let freed: u64 = self.owned(path).iter().map(|p| self.remove(path, p)).sum();
        drop(hold);
        self.settle();
        if !owned::is_claimed(path) {
            self.report.trimmed_roots.push(path.to_path_buf());
            return Some(freed);
        }
        if !self.opts.dry_run {
            owned::remove_empty_shell(path);
            // a command that started meanwhile has its lease directory there: its root stays registered
            if !lease::dir(path).exists() {
                index::forget(self.opts.home, path);
            }
        }
        self.report.removed_roots.push(path.to_path_buf());
        Some(freed)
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
        if gone.is_empty() {
            return;
        }
        let Some(hold) = self.take(root) else { return };
        for p in gone {
            self.remove(root, &p);
        }
        drop(hold);
        self.settle();
    }

    /// Free about `need` bytes from a root that stays: scratch first, then whole cargo units, then stores. `None`
    /// when the root is in use.
    fn trim(&mut self, path: &Path, need: u64) -> Option<u64> {
        let hold = self.take(path)?;
        let own = self.owned(path);
        let (trees, stores) = (owned::cargo_trees(path), owned::stores(path));
        let mut freed = 0;
        // scratch and one-off directories (`owned` lists them first)
        for p in own
            .iter()
            .filter(|p| !trees.contains(p) && !stores.contains(p))
        {
            if freed < need {
                freed += self.remove(path, p);
            }
        }
        for tree in own.iter().filter(|p| trees.contains(p)) {
            if freed < need {
                freed += self.evict_units(tree, need - freed);
            }
        }
        for p in own.iter().filter(|p| stores.contains(p)) {
            if freed < need {
                freed += self.remove(path, p);
            }
        }
        drop(hold);
        self.settle();
        self.report.trimmed_roots.push(path.to_path_buf());
        Some(freed)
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
        let marked = owned::is_claimed(&entry.path);
        if !marked {
            self.report.unmarked.push(entry.path.clone());
        }
        if !dry {
            self.report.freed += owned::empty_trash(&entry.path);
            lease::sweep_stale(&entry.path, now);
        }
        if !marked && self.owned(&entry.path).is_empty() {
            // not marked as wj's and no cargo tree wj marked: whatever it holds, under whatever names, is
            // somebody's data
            return None;
        }
        let mut root = Root {
            in_use: in_use(&entry.path, now),
            entry,
            bytes: 0,
        };
        if root.in_use {
            self.note_in_use(&root.entry.path);
            return Some(root);
        }
        if age(now, Some(index::at(root.entry.last_use))) > ROOT_TTL {
            match self.remove_root(&root.entry.path) {
                Some(_) if marked => return None,
                Some(_) => {}
                None => root.in_use = true,
            }
            return Some(root);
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
        staged: Vec::new(),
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
    if let Some(hook) = opts.before_budget {
        hook();
    }
    // `index::entries` is least recently used first, and `visit` keeps the order
    for root in &mut roots {
        if root.in_use || excess == 0 {
            continue;
        }
        // sizing every root took a while: whether this one is in use is asked again now, with the root taken
        let path = root.entry.path.clone();
        let freed = if root.bytes <= excess {
            pass.remove_root(&path)
        } else {
            pass.trim(&path, excess)
        };
        root.in_use = freed.is_none();
        excess = excess.saturating_sub(freed.unwrap_or(0));
        root.bytes = root.bytes.saturating_sub(freed.unwrap_or(0));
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
                pass.report.line(opts.budget, opts.free_bytes)
            ),
        );
    }
    pass.report
}
