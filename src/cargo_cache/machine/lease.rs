//! Leases: a running `wj` says "this root is in use" with a file it keeps fresh and a lock it holds.
//!
//! A lease is `<root>/.wj-leases/<pid>-<n>.lease`. Its holder rewrites it every [`HEARTBEAT`], so its modification
//! time is a heartbeat; the GC counts a root as leased while any lease in it is younger than [`LEASE_TTL`]. No process
//! table is consulted: a holder that was killed stops beating, and its lease runs out by itself.
//!
//! The heartbeat alone leaves a gap between the GC's look and its delete. The root lock closes it: a holder also
//! keeps a shared lock on `<root>/.wj-leases/lock` for its lifetime, and the GC removes something from a root only
//! while it holds that lock exclusively ([`quiesce`]), having looked for heartbeats after it got the lock. A lease
//! taken while the GC is moving things out waits the few renames that takes; one taken before makes the GC skip the
//! root. Where the filesystem has no file locks, the heartbeat is all there is.
//!
//! The heartbeat runs on a thread of its own, inside the context of the thread that took the lease (the driver's
//! narration state: a lease taken inside a quiet build beats on a quiet thread). The cache names no such context: it
//! defines the hand-off ([`HandOff`]) and the layer above installs how to capture one ([`carry_hand_offs_with`]).

use super::super::active::Held;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime};

pub const HEARTBEAT: Duration = Duration::from_secs(30);
/// A lease whose last heartbeat is older than this belongs to a process that is gone.
pub const LEASE_TTL: Duration = Duration::from_secs(5 * 60);

/// How often `acquire` starts over when the lease directory vanishes under it. A GC removes a root's empty shell
/// once; the bound only has to outlast that (and the test that removes it in a loop).
const ACQUIRE_TRIES: usize = 4096;

const DIR: &str = ".wj-leases";
const LOCK: &str = "lock";

pub fn dir(root: &Path) -> PathBuf {
    root.join(DIR)
}

/// A lock file every OS can lock (Windows needs read or write access on the handle).
fn lock_file(root: &Path, create: bool) -> std::io::Result<File> {
    File::options()
        .read(true)
        .append(true)
        .create(create)
        .open(dir(root).join(LOCK))
}

/// A leased root; given back when dropped.
#[must_use = "the root is leased only while this value lives"]
pub struct Lease {
    path: PathBuf,
    stop: Option<Sender<()>>,
    beat: Option<JoinHandle<()>>,
    /// The shared root lock (absent where the filesystem cannot lock).
    _lock: Option<Held>,
}

/// Rewrite an existing lease file (never create one: a lease that was given back stays gone).
fn beat(path: &Path) {
    if let Ok(mut f) = File::options().write(true).truncate(true).open(path) {
        let _ = writeln!(f, "{}", std::process::id());
    }
}

/// Lease `root`. `None` when the lease cannot be written (the command goes on; nothing else protects the root from
/// a GC then but a build's own tree lock).
pub fn acquire(root: &Path) -> Option<Lease> {
    acquire_beating(root, HEARTBEAT, installed())
}

/// The context a thread that takes a lease hands its heartbeat thread, captured on the taking thread.
pub trait HandOff: Send {
    /// Run `work` on the calling thread (the heartbeat thread) inside the captured context.
    fn within(self: Box<Self>, work: Box<dyn FnOnce()>);
}

/// Captures the calling thread's context for a lease's heartbeat thread; called on the thread that takes the lease.
pub type Capture = Arc<dyn Fn() -> Box<dyn HandOff> + Send + Sync>;

/// The capture the driver installed; none: the heartbeat thread runs in a context of its own.
static HAND_OFFS: Mutex<Option<Capture>> = Mutex::new(None);

/// Install how a lease's heartbeat thread gets the context of the thread that took the lease (the driver's
/// narration state). The latest install wins.
pub fn carry_hand_offs_with(capture: Capture) {
    *HAND_OFFS.lock().unwrap_or_else(|e| e.into_inner()) = Some(capture);
}

/// The installed capture, if any.
pub fn installed() -> Option<Capture> {
    HAND_OFFS.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// The context of the thread that took a lease, on its way to the heartbeat thread.
struct Carried(Option<Box<dyn HandOff>>);

impl Carried {
    /// Capture this thread's context through `hand_offs` (nothing to capture without one).
    fn capture(hand_offs: Option<&Capture>) -> Self {
        Carried(hand_offs.map(|capture| capture()))
    }

    /// Run `work` on this thread inside the captured context.
    fn within(self, work: impl FnOnce() + 'static) {
        match self.0 {
            Some(hand_off) => hand_off.within(Box::new(work)),
            None => work(),
        }
    }
}

/// One try: the directory, the shared lock, then the lease file. `None` when the directory vanished in between (a GC
/// removed the root's empty shell): the caller starts over.
fn try_acquire(root: &Path) -> Option<(PathBuf, Option<File>)> {
    let dir = dir(root);
    fs::create_dir_all(&dir).ok()?;
    // waits only while a GC is moving things out of this root; a filesystem without locks gives no lock
    let lock = lock_file(root, true)
        .ok()
        .filter(|f| f.lock_shared().is_ok());
    let pid = std::process::id();
    for n in 0..4096 {
        let p = dir.join(format!("{pid}-{n}.lease"));
        match File::options().write(true).create_new(true).open(&p) {
            Ok(mut file) => {
                let _ = writeln!(file, "{pid}");
                return Some((p, lock));
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(_) => return None,
        }
    }
    None
}

/// Lease `root`, rewriting the lease every `every` on a thread that runs inside the context `hand_offs` captures here.
pub fn acquire_beating(root: &Path, every: Duration, hand_offs: Option<Capture>) -> Option<Lease> {
    let (path, lock) = (0..ACQUIRE_TRIES).find_map(|_| try_acquire(root))?;
    let (stop, stopped) = channel::<()>();
    let beat_path = path.clone();
    // captured here, on the thread that takes the lease, and applied on the heartbeat thread
    let carried = Carried::capture(hand_offs.as_ref());
    let beat = std::thread::Builder::new()
        .name("wj-cache-lease".into())
        .spawn(move || {
            carried.within(move || {
                while let Err(RecvTimeoutError::Timeout) = stopped.recv_timeout(every) {
                    beat(&beat_path);
                }
            })
        })
        .ok();
    Some(Lease {
        path,
        stop: Some(stop),
        beat,
        _lock: lock.map(Held),
    })
}

impl Drop for Lease {
    fn drop(&mut self) {
        // the heartbeat ends first, so it cannot write the file after it is removed
        drop(self.stop.take());
        if let Some(beat) = self.beat.take() {
            let _ = beat.join();
        }
        let _ = fs::remove_file(&self.path);
    }
}

fn leases(root: &Path) -> Vec<(PathBuf, Option<SystemTime>)> {
    let Ok(rd) = fs::read_dir(dir(root)) else {
        return Vec::new();
    };
    rd.flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "lease"))
        .map(|p| {
            let t = fs::metadata(&p).and_then(|m| m.modified()).ok();
            (p, t)
        })
        .collect()
}

/// Did the lease beat within [`LEASE_TTL`] of `now`? A heartbeat that cannot be read, or one from after `now`, counts.
fn fresh(heartbeat: Option<SystemTime>, now: SystemTime) -> bool {
    heartbeat.is_none_or(|t| now.duration_since(t).map_or(true, |age| age < LEASE_TTL))
}

/// Does a lease in `root` have a fresh heartbeat at `now`?
pub fn live(root: &Path, now: SystemTime) -> bool {
    leases(root).into_iter().any(|(_, t)| fresh(t, now))
}

/// Is `root` leased at `now`: a fresh heartbeat, or somebody holding the root lock? Looks only, creates nothing.
pub fn busy(root: &Path, now: SystemTime) -> bool {
    live(root, now)
        || lock_file(root, false)
            .is_ok_and(|f| matches!(f.try_lock(), Err(std::fs::TryLockError::WouldBlock)))
}

/// The GC's hold on a root while it moves things out of it; released when dropped.
#[must_use = "the root is quiet only while this value lives"]
pub struct Quiet {
    _lock: Option<Held>,
}

/// Take `root` for the GC: `None` when a lease holds it. The exclusive root lock comes first and the look for
/// heartbeats second, so a lease is either seen here or waits in `acquire` until the hold is dropped.
pub fn quiesce(root: &Path, now: SystemTime) -> Option<Quiet> {
    let _ = fs::create_dir_all(dir(root));
    let lock = match lock_file(root, true) {
        Ok(f) => match f.try_lock() {
            Ok(()) => Some(f),
            Err(std::fs::TryLockError::WouldBlock) => return None,
            // no file locks here: the heartbeats decide alone
            Err(std::fs::TryLockError::Error(_)) => None,
        },
        Err(_) => None,
    };
    (!live(root, now)).then_some(Quiet {
        _lock: lock.map(Held),
    })
}

/// Remove the leases of processes that are gone. The directory and its lock file stay: a lease being taken right
/// now is between creating one and writing into it.
pub fn sweep_stale(root: &Path, now: SystemTime) {
    for (p, t) in leases(root) {
        if !fresh(t, now) {
            let _ = fs::remove_file(p);
        }
    }
}

/// Part of removing a root's empty shell: drop the lease directory when it holds no lease. A lease being taken at
/// this moment finds its directory gone and starts over (`try_acquire`).
pub fn remove_empty_dir(root: &Path) {
    if leases(root).is_empty() {
        let _ = fs::remove_file(dir(root).join(LOCK));
    }
    let _ = fs::remove_dir(dir(root));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lease_is_live_until_given_back_and_its_heartbeat_keeps_it_fresh() {
        let tmp = tempfile::tempdir().unwrap();
        let lease = acquire_beating(tmp.path(), Duration::from_millis(20), None).unwrap();
        let file = lease.path.clone();
        let old = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
        fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(old)
            .unwrap();
        // the next heartbeat rewrites the file: its time moves on from the old one
        let moved = (0..500).any(|_| {
            std::thread::sleep(Duration::from_millis(10));
            fs::metadata(&file).unwrap().modified().unwrap() != old
        });
        assert!(moved, "the heartbeat rewrites the lease");
        let now = fs::metadata(&file).unwrap().modified().unwrap();
        assert!(live(tmp.path(), now));
        drop(lease);
        assert!(!file.exists(), "a lease given back is removed");
        assert!(!live(tmp.path(), now));
    }

    #[test]
    fn a_lease_without_a_heartbeat_runs_out() {
        let tmp = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir(tmp.path())).unwrap();
        let file = dir(tmp.path()).join("7-0.lease");
        fs::write(&file, "7\n").unwrap();
        let beat_at = fs::metadata(&file).unwrap().modified().unwrap();
        assert!(live(tmp.path(), beat_at + Duration::from_secs(60)));
        let later = beat_at + LEASE_TTL + Duration::from_secs(1);
        assert!(
            !live(tmp.path(), later),
            "no process table is asked: a silent lease is dead"
        );
        sweep_stale(tmp.path(), later);
        assert!(!file.exists(), "a dead lease is swept");
        assert!(
            dir(tmp.path()).exists(),
            "the directory stays: a lease may be on its way in"
        );
    }

    /// The GC removes the empty shell of a root (its lease directory included) while a command starts in that root:
    /// the command still gets its lease, every time.
    #[test]
    fn a_lease_is_always_granted_while_a_gc_removes_the_empty_lease_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        let gc_root = root.clone();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stopped = stop.clone();
        let carried = Carried::capture(installed().as_ref());
        let gc = std::thread::spawn(move || {
            carried.within(move || {
                while !stopped.load(std::sync::atomic::Ordering::Relaxed) {
                    remove_empty_dir(&gc_root);
                }
            })
        });
        let refused = (0..3000)
            .filter(|_| acquire_beating(&root, Duration::from_secs(3600), installed()).is_none())
            .count();
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        gc.join().unwrap();
        assert_eq!(refused, 0, "a command ran unleased");
    }

    #[test]
    fn the_gc_cannot_take_a_root_a_lease_holds_and_takes_it_once_the_lease_is_given_back() {
        let tmp = tempfile::tempdir().unwrap();
        let lease = acquire(tmp.path()).unwrap();
        let now = fs::metadata(&lease.path).unwrap().modified().unwrap();
        // long after the heartbeat ran out, the lock alone still says the holder lives
        let much_later = now + LEASE_TTL + LEASE_TTL;
        assert!(busy(tmp.path(), much_later));
        assert!(quiesce(tmp.path(), much_later).is_none());
        drop(lease);
        assert!(!busy(tmp.path(), much_later));
        assert!(quiesce(tmp.path(), much_later).is_some());
    }
}
