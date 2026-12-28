//! One budget for every cache root on the machine (`cargo_cache::machine`).
//!
//! Each checkout or CI lane can have a cache root of its own (`WJ_CARGO_TARGET_ROOT`). A budget per root bounds
//! nothing then: a hundred roots that each fit their budget filled a disk. The gates here: the total over all roots is
//! what the budget is compared with, eviction is least recently used first, a root a build leases is never touched, a
//! root unused for seven days goes whole, a GC that dies between rename and delete leaves nothing half-deleted, and
//! the automatic GC runs once a day.

#[path = "common/scratch.rs"]
mod scratch;
use scratch::Scratch;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};
use windjammer::cargo_cache::machine::{
    self, gc::ROOT_TTL, index, lease, owned, Gc, GcOptions, GcReport,
};

const HOUR: Duration = Duration::from_secs(3600);
const DAY: Duration = Duration::from_secs(24 * 3600);
/// What every seeded root holds.
const ROOT_BYTES: u64 = 8192;

/// A machine with its index in `<scratch>/index` and cache roots in `<scratch>/roots/<name>`.
struct Machine {
    scratch: Scratch,
    now: SystemTime,
}

impl Machine {
    fn new(tag: &str) -> Machine {
        Machine {
            scratch: Scratch::new(tag),
            now: SystemTime::now(),
        }
    }

    fn home(&self) -> PathBuf {
        self.scratch.join("index")
    }

    /// A root holding `ROOT_BYTES` in a store wj owns, last used `idle` ago.
    fn root(&self, name: &str, idle: Duration) -> PathBuf {
        let root = self.scratch.join("roots").join(name);
        fs::create_dir_all(root.join("host")).unwrap();
        fs::write(
            root.join("host").join("blob"),
            vec![7u8; ROOT_BYTES as usize],
        )
        .unwrap();
        index::register(&self.home(), &root, self.now - idle);
        index::root_key(&root)
    }

    fn gc_at(&self, budget: u64, now: SystemTime, dry_run: bool) -> GcReport {
        let home = self.home();
        match settled(|| {
            machine::gc(&GcOptions {
                home: &home,
                now,
                budget,
                dry_run,
            })
        }) {
            Gc::Ran(report) => report,
            other => panic!("the GC did not run: {other:?}"),
        }
    }

    fn gc(&self, budget: u64) -> GcReport {
        self.gc_at(budget, self.now, false)
    }

    fn registered(&self) -> Vec<PathBuf> {
        index::entries(&self.home())
            .into_iter()
            .map(|e| e.path)
            .collect()
    }
}

/// The outcome of `run` once nobody else has the GC's turn. Another test thread that starts a process at the wrong
/// moment carries this process's lock handle for an instant (from its fork to its exec), which reads as `Busy`.
fn settled(run: impl Fn() -> Gc) -> Gc {
    for _ in 0..500 {
        match run() {
            Gc::Busy => std::thread::sleep(Duration::from_millis(10)),
            other => return other,
        }
    }
    Gc::Busy
}

fn holds_its_content(root: &Path) -> bool {
    root.join("host").join("blob").is_file()
}

/// The P0 itself: five roots, each well under the budget alone, together over it. The budget is for the sum, and the
/// least recently used roots pay.
#[test]
fn roots_that_fit_one_by_one_but_not_together_are_evicted_least_recently_used_first() {
    let m = Machine::new("machine-gc-lru");
    // registered out of order: the index, not the creation order, decides
    let r3 = m.root("r3", 3 * HOUR);
    let r1 = m.root("r1", 5 * HOUR);
    let r5 = m.root("r5", HOUR);
    let r2 = m.root("r2", 4 * HOUR);
    let r4 = m.root("r4", 2 * HOUR);
    let report = m.gc(2 * ROOT_BYTES);
    assert_eq!(report.total_before, 5 * ROOT_BYTES);
    for gone in [&r1, &r2, &r3] {
        assert!(
            !gone.exists(),
            "{} is among the three least recently used: evicted whole",
            gone.display()
        );
    }
    for kept in [&r4, &r5] {
        assert!(
            holds_its_content(kept),
            "{} is among the two most recently used: untouched",
            kept.display()
        );
    }
    assert_eq!(
        report.removed_roots,
        vec![r1, r2, r3],
        "least recently used first"
    );
    assert_eq!(report.total_after, 2 * ROOT_BYTES);
    assert_eq!(report.freed, 3 * ROOT_BYTES);
    assert_eq!(
        m.registered(),
        vec![r4, r5],
        "an evicted root leaves the index"
    );
}

#[test]
fn a_total_within_the_budget_evicts_nothing() {
    let m = Machine::new("machine-gc-fits");
    let roots = [m.root("a", 3 * HOUR), m.root("b", HOUR)];
    let report = m.gc(2 * ROOT_BYTES);
    assert_eq!(report.freed, 0);
    assert!(roots.iter().all(|r| holds_its_content(r)));
}

/// A root a build leases is skipped, however old: the next least recently used root pays instead.
#[test]
fn a_leased_root_survives_the_budget_and_the_next_root_pays() {
    let m = Machine::new("machine-gc-lease");
    let oldest = m.root("oldest", 5 * HOUR);
    let middle = m.root("middle", 3 * HOUR);
    let newest = m.root("newest", HOUR);
    let _build = machine::lease_root(&oldest).expect("lease");
    let report = m.gc(2 * ROOT_BYTES);
    assert!(holds_its_content(&oldest), "a leased root is never evicted");
    assert!(
        !middle.exists(),
        "the least recently used root without a lease pays"
    );
    assert!(holds_its_content(&newest));
    assert_eq!(report.in_use, vec![oldest.clone()]);
    assert_eq!(report.removed_roots, vec![middle]);
    assert!(m.registered().contains(&oldest));
}

#[test]
fn a_leased_root_survives_seven_days_without_use_and_goes_once_the_lease_ends() {
    let m = Machine::new("machine-gc-lease-ttl");
    let stale = m.root("stale", ROOT_TTL + DAY);
    let build = machine::lease_root(&stale).expect("lease");
    m.gc(u64::MAX);
    assert!(holds_its_content(&stale), "a build still runs in the root");
    drop(build);
    let report = m.gc(u64::MAX);
    assert!(!stale.exists(), "the lease ended: the unused root goes");
    assert_eq!(report.removed_roots, vec![stale]);
}

/// A lease is a heartbeat, not a pid: one that stopped beating (its build was killed) protects nothing.
#[test]
fn a_lease_whose_heartbeat_stopped_does_not_protect_the_root() {
    let m = Machine::new("machine-gc-dead-lease");
    let root = m.root("root", ROOT_TTL + DAY);
    fs::create_dir_all(lease::dir(&root)).unwrap();
    let dead = lease::dir(&root).join("1-0.lease");
    fs::write(&dead, "1\n").unwrap();
    fs::File::options()
        .write(true)
        .open(&dead)
        .unwrap()
        .set_modified(m.now - lease::LEASE_TTL - HOUR)
        .unwrap();
    m.gc(u64::MAX);
    assert!(!root.exists());
}

#[test]
fn a_root_unused_for_seven_days_is_removed_whole_and_a_younger_one_stays() {
    let m = Machine::new("machine-gc-ttl");
    let stale = m.root("stale", ROOT_TTL + HOUR);
    let fresh = m.root("fresh", ROOT_TTL - HOUR);
    // far under the budget: age alone removes the root
    let report = m.gc(u64::MAX);
    assert!(
        !stale.exists(),
        "unused for seven days: the directory is gone"
    );
    assert!(holds_its_content(&fresh));
    assert_eq!(report.removed_roots, vec![stale]);
    assert_eq!(m.registered(), vec![fresh]);
}

/// Only what wj wrote is deleted: a compiler's own build under `cargo-target` and a stranger's file stay, and so does
/// the directory that holds them.
#[test]
fn removing_a_root_leaves_what_wj_did_not_create() {
    let m = Machine::new("machine-gc-unmanaged");
    let root = m.root("root", ROOT_TTL + DAY);
    let own_build = root.join("cargo-target").join("release").join("wj");
    let wj_tree = root.join("cargo-target").join("shared");
    fs::create_dir_all(own_build.parent().unwrap()).unwrap();
    fs::write(&own_build, b"binary").unwrap();
    fs::create_dir_all(&wj_tree).unwrap();
    fs::write(wj_tree.join(".wj-cache-root"), b"").unwrap();
    fs::write(wj_tree.join("artifact"), vec![1u8; 4096]).unwrap();
    fs::write(root.join("notes.txt"), b"mine").unwrap();
    assert_eq!(owned::unmanaged(&root).len(), 2);
    m.gc(u64::MAX);
    assert!(
        !root.join("host").exists() && !wj_tree.exists(),
        "wj's own content is gone"
    );
    assert!(
        own_build.is_file() && root.join("notes.txt").is_file(),
        "what wj did not create is never deleted"
    );
}

/// A GC killed after the rename and before the delete: the item is whole in the trash, nothing is half-deleted, the
/// index still describes the root, and the next GC finishes the job.
#[test]
fn a_crash_between_rename_and_delete_leaves_the_index_consistent_and_the_next_gc_cleans_up() {
    let m = Machine::new("machine-gc-crash");
    let root = m.root("root", HOUR);
    fs::create_dir_all(root.join("analysis")).unwrap();
    fs::write(root.join("analysis").join("entry.json"), vec![1u8; 100]).unwrap();
    // the first half of `owned::remove`, then "the process dies"
    let staged = owned::stage(&root, &root.join("host")).unwrap();
    assert!(
        !root.join("host").exists(),
        "the store left the cache in one step"
    );
    assert!(staged.join("blob").is_file(), "and sits whole in the trash");
    assert!(
        !owned::owned(&root)
            .iter()
            .any(|p| p.starts_with(root.join(owned::TRASH))),
        "the trash is not cache content"
    );
    assert_eq!(
        m.registered(),
        vec![root.clone()],
        "the root is still registered"
    );
    assert_eq!(
        machine::status(&m.home(), m.now).total_bytes,
        100,
        "and measured without the staged item"
    );

    let report = m.gc(u64::MAX);
    assert!(
        !root.join(owned::TRASH).exists(),
        "the next GC empties the trash"
    );
    assert_eq!(report.freed, ROOT_BYTES);
    assert!(
        root.join("analysis").join("entry.json").is_file(),
        "what was not being removed is intact"
    );
    let entries = index::entries(&m.home());
    assert_eq!(entries.len(), 1);
    assert_eq!(
        (entries[0].path.clone(), entries[0].bytes),
        (root, 100),
        "the index records what is on disk"
    );
}

/// The same crash while a whole root was going: the next GC completes the removal.
#[test]
fn a_crash_while_removing_a_whole_root_is_completed_by_the_next_gc() {
    let m = Machine::new("machine-gc-crash-root");
    let root = m.root("root", ROOT_TTL + DAY);
    owned::stage(&root, &root.join("host")).unwrap();
    assert_eq!(
        m.registered(),
        vec![root.clone()],
        "the entry is dropped only after the root is gone"
    );
    m.gc(u64::MAX);
    assert!(!root.exists());
    assert!(m.registered().is_empty());
}

#[test]
fn the_daily_stamp_prevents_a_second_gc_within_the_day() {
    let m = Machine::new("machine-gc-daily");
    let home = m.home();
    let daily = |now: SystemTime| {
        machine::daily(&GcOptions {
            home: &home,
            now,
            budget: u64::MAX,
            dry_run: false,
        })
    };
    assert!(machine::gc_due(&home, m.now), "no GC ever ran");
    assert!(matches!(daily(m.now), Gc::Ran(_)));
    assert!(!machine::gc_due(&home, m.now + HOUR));

    // work for a GC appears an hour later: the stamp holds it back until a day has passed
    let stale = m.root("stale", ROOT_TTL + DAY);
    assert!(matches!(daily(m.now + HOUR), Gc::NotDue));
    assert!(
        holds_its_content(&stale),
        "a second GC within the day does not run"
    );
    assert!(matches!(daily(m.now + 23 * HOUR), Gc::NotDue));
    assert!(machine::gc_due(&home, m.now + 25 * HOUR));
    assert!(matches!(daily(m.now + 25 * HOUR), Gc::Ran(_)));
    assert!(!stale.exists(), "the next day's GC does");
    let log = fs::read_to_string(home.join("gc.log")).unwrap();
    assert_eq!(log.lines().count(), 2, "one line per GC that ran:\n{log}");
}

#[test]
fn two_processes_never_collect_at_once() {
    let m = Machine::new("machine-gc-lock");
    let stale = m.root("stale", ROOT_TTL + DAY);
    let other = index::try_lock(&m.home()).expect("the other GC's turn");
    let home = m.home();
    let opts = GcOptions {
        home: &home,
        now: m.now,
        budget: 0,
        dry_run: false,
    };
    assert!(matches!(machine::gc(&opts), Gc::Busy));
    assert!(matches!(machine::daily(&opts), Gc::Busy));
    assert!(
        holds_its_content(&stale),
        "a GC that did not get its turn deletes nothing"
    );
    drop(other);
    assert!(matches!(settled(|| machine::gc(&opts)), Gc::Ran(_)));
    assert!(!stale.exists());
}

fn aged_dir(path: &Path, idle: Duration, now: SystemTime) {
    fs::create_dir_all(path).unwrap();
    let file = path.join("data");
    fs::write(&file, vec![3u8; 2048]).unwrap();
    fs::File::options()
        .write(true)
        .open(&file)
        .unwrap()
        .set_modified(now - idle)
        .unwrap();
}

/// In a root that is in daily use: test scratch lives a day past its last write, a one-off directory a week.
#[test]
fn scratch_and_one_off_directories_age_out_of_a_root_in_use() {
    let m = Machine::new("machine-gc-scratch");
    let root = m.root("root", HOUR);
    let dir = |rel: &str| root.join(rel);
    aged_dir(&dir("test-scratch/old-target"), 25 * HOUR, m.now);
    aged_dir(&dir("test-scratch/todays-target"), 23 * HOUR, m.now);
    aged_dir(&dir("histscrub-rehearsal"), 8 * DAY, m.now);
    aged_dir(&dir("histscrub-current"), 6 * DAY, m.now);
    aged_dir(&dir("somebody-elses"), 30 * DAY, m.now);
    let report = m.gc(u64::MAX);
    assert!(!dir("test-scratch/old-target").exists() && !dir("histscrub-rehearsal").exists());
    assert!(dir("test-scratch/todays-target").exists() && dir("histscrub-current").exists());
    assert!(
        dir("somebody-elses").exists(),
        "a directory wj does not know is never deleted"
    );
    assert_eq!(report.freed, 2 * 2048);
    assert!(holds_its_content(&root));
}

/// Scratch counts against the budget and is the first thing a root that stays gives up.
#[test]
fn scratch_counts_in_the_budget_and_goes_before_the_stores() {
    let m = Machine::new("machine-gc-trim");
    let root = m.root("root", HOUR);
    aged_dir(&root.join("test-scratch/target"), HOUR, m.now);
    aged_dir(&root.join("histscrub-run"), HOUR, m.now);
    assert_eq!(
        machine::status(&m.home(), m.now).total_bytes,
        ROOT_BYTES + 2 * 2048
    );
    let report = m.gc(ROOT_BYTES);
    assert!(!root.join("test-scratch/target").exists() && !root.join("histscrub-run").exists());
    assert!(
        holds_its_content(&root),
        "the stores stay while scratch covers the excess"
    );
    assert_eq!(report.trimmed_roots, vec![root]);
    assert_eq!(report.total_after, ROOT_BYTES);
}

/// A root inside another root's `test-scratch` (a test that points `WJ_CARGO_TARGET_ROOT` there) is counted once,
/// as itself.
#[test]
fn a_root_nested_in_another_roots_scratch_is_counted_once() {
    let m = Machine::new("machine-gc-nested");
    let outer = m.root("outer", HOUR);
    let inner = outer.join("test-scratch").join("e2e-target");
    aged_dir(&inner.join("host"), HOUR, m.now);
    index::register(&m.home(), &inner, m.now - HOUR);
    let status = machine::status(&m.home(), m.now);
    assert_eq!(status.roots.len(), 2);
    assert_eq!(status.total_bytes, ROOT_BYTES + 2048);
}

#[test]
fn a_dry_run_reports_the_same_and_deletes_nothing() {
    let m = Machine::new("machine-gc-dry");
    let old = m.root("old", 3 * HOUR);
    let new = m.root("new", HOUR);
    let stale = m.root("stale", ROOT_TTL + DAY);
    let report = m.gc_at(ROOT_BYTES, m.now, true);
    assert_eq!(report.removed_roots, vec![stale.clone(), old.clone()]);
    assert_eq!(report.freed, 2 * ROOT_BYTES);
    assert!(
        [&old, &new, &stale].iter().all(|r| holds_its_content(r)),
        "a dry run deletes nothing"
    );
    assert_eq!(m.registered().len(), 3, "and leaves the index alone");
    assert!(machine::gc_due(&m.home(), m.now), "and is not the day's GC");
}

/// A root registers before its first command creates it, so a missing directory is no reason to forget it at once;
/// an entry that stays without a directory for a day goes.
#[test]
fn a_root_whose_directory_stays_gone_leaves_the_index() {
    let m = Machine::new("machine-gc-gone");
    let gone = m.root("gone", 2 * DAY);
    let not_yet_created = m.root("not-yet-created", HOUR);
    let kept = m.root("kept", HOUR);
    fs::remove_dir_all(&gone).unwrap();
    fs::remove_dir_all(&not_yet_created).unwrap();
    let report = m.gc(u64::MAX);
    assert_eq!(report.roots, 1);
    let mut registered = m.registered();
    registered.sort();
    assert_eq!(registered, vec![kept, not_yet_created]);
}

/// Registering is one small file per root, rewritten at most once an hour, and keeps the size the last GC measured.
#[test]
fn registering_records_the_last_use_and_keeps_the_measured_size() {
    let m = Machine::new("machine-gc-register");
    let root = m.root("root", 3 * HOUR);
    m.gc(u64::MAX);
    assert_eq!(index::entries(&m.home())[0].bytes, ROOT_BYTES);
    index::register(&m.home(), &root, m.now - 3 * HOUR + Duration::from_secs(60));
    assert_eq!(
        index::entries(&m.home())[0].last_use,
        index::secs(m.now - 3 * HOUR),
        "within the hour: not rewritten"
    );
    index::register(&m.home(), &root, m.now);
    let entry = index::entries(&m.home()).remove(0);
    assert_eq!(
        (entry.last_use, entry.bytes),
        (index::secs(m.now), ROOT_BYTES)
    );
}

// ---- the `wj` binary ------------------------------------------------------------------------------------------

const WJ: &str = env!("CARGO_BIN_EXE_wj");

/// A `wj` whose home, platform cache directory and cache root all lie in `scratch`: nothing of the real machine's
/// index is read or written.
fn wj(scratch: &Path, args: &[&str]) -> std::process::Command {
    let home = scratch.join("home");
    let mut c = std::process::Command::new(WJ);
    c.args(args)
        .current_dir(scratch)
        .env("HOME", &home)
        .env("USERPROFILE", &home)
        .env("LOCALAPPDATA", home.join("AppData").join("Local"))
        .env("XDG_CACHE_HOME", home.join(".cache"))
        .env("WJ_CARGO_TARGET_ROOT", scratch.join("root"))
        .env("NO_COLOR", "1")
        .env_remove("WJ_USE_LOCAL_TARGET");
    c
}

/// Where that `wj` keeps its index, by the same rule it uses.
fn index_of(scratch: &Path) -> PathBuf {
    let home = scratch.join("home");
    let get = |k: &str| match k {
        "HOME" | "USERPROFILE" => Some(home.display().to_string()),
        "LOCALAPPDATA" => Some(home.join("AppData").join("Local").display().to_string()),
        "XDG_CACHE_HOME" => Some(home.join(".cache").display().to_string()),
        _ => None,
    };
    windjammer::compiler_config::cache_root_from_lookup(get).join("machine")
}

fn seeded_root(scratch: &Path, index: &Path, name: &str, idle: Duration) -> PathBuf {
    let root = scratch.join(name);
    fs::create_dir_all(root.join("host")).unwrap();
    fs::write(
        root.join("host").join("blob"),
        vec![7u8; ROOT_BYTES as usize],
    )
    .unwrap();
    index::register(index, &root, SystemTime::now() - idle);
    index::root_key(&root)
}

fn text(out: &std::process::Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

#[test]
fn wj_cache_status_lists_every_root_the_total_and_the_configured_budget_and_deletes_nothing() {
    let scratch = Scratch::new("machine-gc-cli-status");
    let index = index_of(&scratch);
    let a = seeded_root(&scratch, &index, "lane-a", HOUR);
    let b = seeded_root(&scratch, &index, "lane-b", ROOT_TTL + DAY);
    fs::create_dir_all(scratch.join("home").join(".wj")).unwrap();
    fs::write(
        scratch.join("home").join(".wj").join("config.toml"),
        "[cache]\nmax_gib = 3\n",
    )
    .unwrap();
    let out = wj(&scratch, &["cache", "status"]).output().unwrap();
    let text = text(&out);
    assert!(out.status.success(), "{text}");
    for want in [
        a.display().to_string(),
        b.display().to_string(),
        "total:   16.0 KiB".into(),
        "budget:  3.0 GiB ([cache] max_gib in ~/.wj/config.toml)".into(),
        "free:".into(),
    ] {
        assert!(text.contains(&want), "missing `{want}` in:\n{text}");
    }
    assert!(
        holds_its_content(&a) && holds_its_content(&b),
        "status only reports"
    );
}

#[test]
fn wj_cache_gc_removes_the_stale_root_and_dry_run_only_says_so() {
    let scratch = Scratch::new("machine-gc-cli-gc");
    let index = index_of(&scratch);
    let used = seeded_root(&scratch, &index, "lane-used", HOUR);
    let stale = seeded_root(&scratch, &index, "lane-stale", ROOT_TTL + DAY);
    let dry = wj(&scratch, &["cache", "gc", "--dry-run"])
        .output()
        .unwrap();
    let dry_text = text(&dry);
    assert!(
        dry.status.success() && dry_text.contains(&format!("would remove {}", stale.display())),
        "{dry_text}"
    );
    assert!(holds_its_content(&stale), "--dry-run deletes nothing");

    let out = wj(&scratch, &["cache", "gc"]).output().unwrap();
    let out_text = text(&out);
    assert!(
        out.status.success() && out_text.contains(&format!("removed {}", stale.display())),
        "{out_text}"
    );
    assert!(!stale.exists());
    assert!(holds_its_content(&used));
}

/// The roots that filled the disk were created before there was an index, and nothing will use most of them again.
/// `--adopt` registers one with the last use its own files show: a root idle for weeks goes at once, one in use
/// yesterday stays, and a directory that is no cache root is refused.
#[test]
fn wj_cache_gc_adopt_registers_an_old_root_dated_by_its_own_files() {
    let scratch = Scratch::new("machine-gc-cli-adopt");
    let index = index_of(&scratch);
    let lane = |name: &str, idle: Duration| {
        let root = scratch.join(name);
        fs::create_dir_all(root.join("host")).unwrap();
        fs::write(
            root.join("host").join("blob"),
            vec![7u8; ROOT_BYTES as usize],
        )
        .unwrap();
        // the stamp every build through wj renews: the root's own record of its last use
        let stamp = root.join(".last_reclaim");
        fs::write(&stamp, b"").unwrap();
        fs::File::options()
            .write(true)
            .open(&stamp)
            .unwrap()
            .set_modified(SystemTime::now() - idle)
            .unwrap();
        root
    };
    let (abandoned, recent) = (lane("lane-abandoned", 30 * DAY), lane("lane-recent", DAY));
    let out = wj(
        &scratch,
        &[
            "cache",
            "gc",
            "--adopt",
            abandoned.to_str().unwrap(),
            "--adopt",
            recent.to_str().unwrap(),
        ],
    )
    .output()
    .unwrap();
    let said = text(&out);
    assert!(out.status.success(), "{said}");
    assert!(
        !abandoned.exists(),
        "idle for a month by its own files: removed at once\n{said}"
    );
    assert!(holds_its_content(&recent));
    assert_eq!(
        index::entries(&index)
            .into_iter()
            .map(|e| e.path)
            .collect::<Vec<_>>(),
        vec![index::root_key(&recent)]
    );

    let strangers = scratch.join("documents");
    fs::create_dir_all(&strangers).unwrap();
    fs::write(strangers.join("notes.txt"), b"mine").unwrap();
    let refused = wj(
        &scratch,
        &["cache", "gc", "--adopt", strangers.to_str().unwrap()],
    )
    .output()
    .unwrap();
    assert!(
        !refused.status.success() && text(&refused).contains("not a wj cache root"),
        "{}",
        text(&refused)
    );
    assert!(strangers.join("notes.txt").is_file());
    assert_eq!(
        index::entries(&index).len(),
        1,
        "a refused directory is not registered"
    );
}

/// A setting the file spells wrong is an error of `wj cache gc`, never a silently different budget.
#[test]
fn a_broken_user_configuration_fails_wj_cache_gc_with_the_file_named() {
    let scratch = Scratch::new("machine-gc-cli-config");
    fs::create_dir_all(scratch.join("home").join(".wj")).unwrap();
    fs::write(
        scratch.join("home").join(".wj").join("config.toml"),
        "[cache]\nmax_gib = \"lots\"\n",
    )
    .unwrap();
    let out = wj(&scratch, &["cache", "gc", "--dry-run"])
        .output()
        .unwrap();
    let text = text(&out);
    assert!(
        !out.status.success() && text.contains("config.toml"),
        "{text}"
    );
}

/// Any `wj` command registers the root it uses and starts the day's GC in the background, without printing a word
/// about it; the next command that day starts none.
#[test]
fn any_wj_invocation_registers_its_root_and_starts_the_daily_gc_in_the_background() {
    let scratch = Scratch::new("machine-gc-cli-daily");
    let index = index_of(&scratch);
    let stale = seeded_root(&scratch, &index, "lane-stale", ROOT_TTL + DAY);
    fs::create_dir_all(scratch.join("root")).unwrap();
    fs::write(
        scratch.join("hello.wj"),
        "fn main() {\n    println(\"hi\")\n}\n",
    )
    .unwrap();
    let out = wj(&scratch, &["check", "hello.wj"]).output().unwrap();
    let said = text(&out);
    assert!(out.status.success(), "{said}");
    assert!(
        !said.contains("gc:") && !said.contains("removed"),
        "the command's own output says nothing of the GC:\n{said}"
    );
    let root = index::root_key(&scratch.join("root"));
    assert!(
        index::entries(&index).iter().any(|e| e.path == root),
        "the invocation registered its cache root"
    );

    // the GC is a detached process: wait for its log line
    let log = index.join("gc.log");
    let logged = (0..600).any(|_| {
        std::thread::sleep(Duration::from_millis(50));
        fs::read_to_string(&log).is_ok_and(|t| t.ends_with('\n'))
    });
    assert!(logged, "the daily GC did not run");
    assert!(
        !stale.exists(),
        "the background GC removed the root unused for seven days"
    );
    assert_eq!(
        fs::read_to_string(&log).unwrap().lines().count(),
        1,
        "one line per GC"
    );

    // the same day: the stamp is fresh, so no second GC starts
    let again = seeded_root(&scratch, &index, "lane-stale-2", ROOT_TTL + DAY);
    assert!(wj(&scratch, &["check", "hello.wj"])
        .output()
        .unwrap()
        .status
        .success());
    std::thread::sleep(Duration::from_millis(1500));
    assert!(holds_its_content(&again), "a second GC ran within the day");
    assert_eq!(fs::read_to_string(&log).unwrap().lines().count(), 1);
}
