//! Build leases: a running build says "this root is in use" with a file it keeps fresh.
//!
//! A lease is `<root>/.wj-leases/<pid>-<n>.lease`. Its holder rewrites it every [`HEARTBEAT`], so its modification
//! time is a heartbeat; the GC counts a root as leased while any lease in it is younger than [`LEASE_TTL`]. No process
//! table is consulted: a holder that was killed stops beating, and its lease runs out by itself.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime};

pub const HEARTBEAT: Duration = Duration::from_secs(30);
/// A lease whose last heartbeat is older than this belongs to a build that is gone.
pub const LEASE_TTL: Duration = Duration::from_secs(5 * 60);

const DIR: &str = ".wj-leases";

pub fn dir(root: &Path) -> PathBuf {
    root.join(DIR)
}

/// A root leased for a build; given back when dropped.
#[must_use = "the root is leased only while this value lives"]
pub struct Lease {
    path: PathBuf,
    stop: Option<Sender<()>>,
    beat: Option<JoinHandle<()>>,
}

/// Rewrite an existing lease file (never create one: a lease that was given back stays gone).
fn beat(path: &Path) {
    if let Ok(mut f) = fs::File::options().write(true).truncate(true).open(path) {
        let _ = writeln!(f, "{}", std::process::id());
    }
}

/// Lease `root` for a build. `None` when the lease cannot be written (the build goes on; nothing else protects the
/// root from a GC then but the build's own tree lock).
pub fn acquire(root: &Path) -> Option<Lease> {
    acquire_beating(root, HEARTBEAT)
}

fn acquire_beating(root: &Path, every: Duration) -> Option<Lease> {
    let dir = dir(root);
    fs::create_dir_all(&dir).ok()?;
    let pid = std::process::id();
    let (path, mut file) = (0..4096).find_map(|n| {
        let p = dir.join(format!("{pid}-{n}.lease"));
        fs::File::options()
            .write(true)
            .create_new(true)
            .open(&p)
            .ok()
            .map(|f| (p, f))
    })?;
    let _ = writeln!(file, "{pid}");
    drop(file);
    let (stop, stopped) = channel::<()>();
    let beat_path = path.clone();
    let beat = std::thread::Builder::new()
        .name("wj-cache-lease".into())
        .spawn(move || {
            while let Err(RecvTimeoutError::Timeout) = stopped.recv_timeout(every) {
                beat(&beat_path);
            }
        })
        .ok();
    Some(Lease {
        path,
        stop: Some(stop),
        beat,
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

/// Does a running build lease `root` at `now`?
pub fn live(root: &Path, now: SystemTime) -> bool {
    leases(root).into_iter().any(|(_, t)| fresh(t, now))
}

/// Remove the leases of builds that are gone.
pub fn sweep_stale(root: &Path, now: SystemTime) {
    for (p, t) in leases(root) {
        if !fresh(t, now) {
            let _ = fs::remove_file(p);
        }
    }
    let _ = fs::remove_dir(dir(root));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lease_is_live_until_given_back_and_its_heartbeat_keeps_it_fresh() {
        let tmp = tempfile::tempdir().unwrap();
        let lease = acquire_beating(tmp.path(), Duration::from_millis(20)).unwrap();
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
        assert!(!dir(tmp.path()).exists());
    }
}
