//! The index itself: one small file per cache root (`roots/<hash>.json`), the GC lock, the daily stamp and the log.
//!
//! A root's entry is its own file, written whole to a temporary name and renamed into place, so registering needs no
//! lock and two processes registering at once cannot damage each other's entry.

use super::super::active::Held;
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// A registered root is rewritten at most this often (its last use is that precise).
const REGISTER_INTERVAL: u64 = 60 * 60;
/// The automatic GC runs at most once in this long.
pub const GC_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);
/// The log is started over past this size.
const LOG_MAX_BYTES: u64 = 256 * 1024;

/// One cache root as the index records it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RootEntry {
    pub path: PathBuf,
    /// Unix seconds of the last `wj` invocation that used the root.
    pub last_use: u64,
    /// Size estimate from the last GC (0 before the first).
    #[serde(default)]
    pub bytes: u64,
}

pub fn secs(t: SystemTime) -> u64 {
    t.duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

pub fn at(secs: u64) -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(secs)
}

fn roots_dir(home: &Path) -> PathBuf {
    home.join("roots")
}

/// The one spelling of a root, the same before and after it is created: absolute, with the part of the path that
/// exists made canonical (links resolved).
pub fn root_key(root: &Path) -> PathBuf {
    let abs = std::path::absolute(root).unwrap_or_else(|_| root.to_path_buf());
    for existing in abs.ancestors() {
        if let (Ok(canon), Ok(rest)) = (fs::canonicalize(existing), abs.strip_prefix(existing)) {
            return if rest.as_os_str().is_empty() {
                canon
            } else {
                canon.join(rest)
            };
        }
    }
    abs
}

fn entry_file(home: &Path, root: &Path) -> PathBuf {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in root.to_string_lossy().bytes() {
        h = (h ^ b as u64).wrapping_mul(0x100000001b3);
    }
    roots_dir(home).join(format!("{h:016x}.json"))
}

fn read_entry(file: &Path) -> Option<RootEntry> {
    serde_json::from_str(&fs::read_to_string(file).ok()?).ok()
}

/// Write `entry` (whole or not at all). Best effort: an index that cannot be written is no error for the caller.
pub fn write_entry(home: &Path, entry: &RootEntry) {
    let file = entry_file(home, &entry.path);
    let Ok(text) = serde_json::to_string(entry) else {
        return;
    };
    if fs::create_dir_all(roots_dir(home)).is_err() {
        return;
    }
    let tmp = file.with_extension(format!("{}.tmp", std::process::id()));
    if fs::write(&tmp, text).is_err() || fs::rename(&tmp, &file).is_err() {
        let _ = fs::remove_file(&tmp);
    }
}

/// Record that `root` was used at `now`. Cheap when it was recorded within the hour: one small read.
pub fn register(home: &Path, root: &Path, now: SystemTime) {
    let path = root_key(root);
    let now = secs(now);
    let known = read_entry(&entry_file(home, &path));
    if known
        .as_ref()
        .is_some_and(|e| e.last_use <= now && now - e.last_use < REGISTER_INTERVAL)
    {
        return;
    }
    write_entry(
        home,
        &RootEntry {
            path,
            last_use: now,
            bytes: known.map_or(0, |e| e.bytes),
        },
    );
}

/// Register a root that was in use before the index existed, with the last use its own files show (`last_use`).
/// `false`, and nothing changes, when the root is already registered.
pub fn adopt(home: &Path, root: &Path, last_use: SystemTime) -> bool {
    let path = root_key(root);
    if read_entry(&entry_file(home, &path)).is_some() {
        return false;
    }
    write_entry(
        home,
        &RootEntry {
            path,
            last_use: secs(last_use),
            bytes: 0,
        },
    );
    true
}

/// Remove the temporary files of registrations that died before their rename (older than an hour).
pub fn sweep_dead_writers(home: &Path, now: SystemTime) {
    let Ok(rd) = fs::read_dir(roots_dir(home)) else {
        return;
    };
    for e in rd
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "tmp"))
    {
        let written = e.metadata().and_then(|m| m.modified()).ok();
        if written
            .and_then(|t| now.duration_since(t).ok())
            .is_some_and(|age| age.as_secs() > REGISTER_INTERVAL)
        {
            let _ = fs::remove_file(e.path());
        }
    }
}

/// Drop `root` from the index.
pub fn forget(home: &Path, root: &Path) {
    let _ = fs::remove_file(entry_file(home, root));
}

/// Every registered root, least recently used first.
pub fn entries(home: &Path) -> Vec<RootEntry> {
    let Ok(rd) = fs::read_dir(roots_dir(home)) else {
        return Vec::new();
    };
    let mut all: Vec<RootEntry> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .filter_map(|p| read_entry(&p))
        .collect();
    all.sort_by(|a, b| (a.last_use, &a.path).cmp(&(b.last_use, &b.path)));
    all
}

/// The GC's turn: held from its first look at the index to its last delete, released when dropped (or when the
/// process ends, even when killed).
#[must_use = "the GC owns the index only while this value lives"]
pub struct GcLock {
    _file: Held,
}

/// Take the GC's turn, or `None` when another process has it (or the lock file cannot be opened). A std advisory
/// file lock: `flock` on Unix, `LockFileEx` on Windows, which needs a handle opened for reading or writing.
pub fn try_lock(home: &Path) -> Option<GcLock> {
    fs::create_dir_all(home).ok()?;
    let file = File::options()
        .read(true)
        .append(true)
        .create(true)
        .open(home.join("gc.lock"))
        .ok()?;
    file.try_lock().ok()?;
    Some(GcLock { _file: Held(file) })
}

fn stamp_file(home: &Path) -> PathBuf {
    home.join("last-gc")
}

/// When the last GC started (Unix seconds), if one ever did.
pub fn last_gc(home: &Path) -> Option<u64> {
    fs::read_to_string(stamp_file(home))
        .ok()?
        .trim()
        .parse()
        .ok()
}

/// Is the automatic GC due at `now`? Not within [`GC_INTERVAL`] of the last one.
pub fn gc_due(home: &Path, now: SystemTime) -> bool {
    let now = secs(now);
    last_gc(home).is_none_or(|last| last > now || now - last >= GC_INTERVAL.as_secs())
}

pub fn stamp(home: &Path, now: SystemTime) {
    let _ = fs::write(stamp_file(home), secs(now).to_string());
}

/// Append one line to the GC log (`gc.log`).
pub fn log_line(home: &Path, line: &str) {
    use std::io::Write;
    let path = home.join("gc.log");
    if fs::metadata(&path).is_ok_and(|m| m.len() > LOG_MAX_BYTES) {
        let _ = fs::remove_file(&path);
    }
    if let Ok(mut f) = File::options().append(true).create(true).open(&path) {
        let _ = writeln!(f, "{line}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_root_has_one_key_before_and_after_it_is_created() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("lanes").join("lane-1");
        let before = root_key(&root);
        fs::create_dir_all(&root).unwrap();
        assert_eq!(before, root_key(&root));
        assert_eq!(before, fs::canonicalize(&root).unwrap());
    }

    #[test]
    fn two_registrations_of_one_root_are_one_entry() {
        let tmp = tempfile::tempdir().unwrap();
        let (home, root) = (tmp.path().join("index"), tmp.path().join("root"));
        let t0 = at(1_000_000);
        register(&home, &root, t0);
        fs::create_dir_all(&root).unwrap();
        register(
            &home,
            &root,
            t0 + Duration::from_secs(2 * REGISTER_INTERVAL),
        );
        let all = entries(&home);
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].last_use, 1_000_000 + 2 * REGISTER_INTERVAL);
    }
}
