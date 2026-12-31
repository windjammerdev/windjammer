//! `wj cache gc`, the machine-wide part of `wj cache status`, and the hook every `wj` invocation runs: register the
//! cache root in use and start the daily GC in the background when it is due.

use crate::cargo_cache::machine::{self, lease, Gc, GcOptions, GcReport};
use crate::cargo_cache::{self, format_size};
use anyhow::Result;
use colored::*;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// The index directory, when the platform cache directory is known (an absolute path). Without a home directory
/// there is no machine-wide place to keep an index, and nothing is registered or collected.
fn index_home() -> Option<PathBuf> {
    Some(crate::compiler_config::machine_cache_dir()).filter(|p| p.is_absolute())
}

/// `[cache] max_gib` of the user's configuration file, if set.
fn configured_gib() -> Result<Option<u64>, String> {
    match crate::compiler_config::user_config_file() {
        Some(file) => Ok(crate::config::UserConfig::load(&file)?.cache.max_gib),
        None => Ok(None),
    }
}

/// The budget in bytes and whether the user configured it.
fn budget(home: &Path) -> Result<(u64, bool), String> {
    let configured = configured_gib()?;
    let disk = cargo_cache::disk_space(home).map(|d| d.total_bytes);
    Ok((
        machine::budget_bytes(configured, disk),
        configured.is_some(),
    ))
}

/// Run at the start of every `wj` command that may write (but `wj cache`): mark and record the cache root in use,
/// lease it for the whole command (the caller keeps the returned lease), and start the daily GC as a detached
/// `wj cache gc-daily` when none ran within the day. Costs a few small file operations; never waits for the GC,
/// prints nothing and cannot fail the command.
pub fn on_invocation() -> Option<machine::Lease> {
    carry_narration_into_leases();
    let home = index_home()?;
    let now = machine::now();
    let lease = machine::enter_root(&home, &cargo_cache::cache_root(), now);
    if machine::gc_due(&home, now) {
        start_daily_gc();
    }
    lease
}

/// A lease's heartbeat thread runs with the narration state of the thread that took the lease. The cache defines
/// the hand-off (`lease::HandOff`) and names no narration; this layer, which may depend on both, supplies it.
struct CarryNarration(crate::narration::Narration);

impl lease::HandOff for CarryNarration {
    fn within(self: Box<Self>, work: Box<dyn FnOnce()>) {
        self.0.within(work)
    }
}

/// This thread's narration state, for the heartbeat thread of the lease it takes.
fn narration_hand_off() -> Box<dyn lease::HandOff> {
    Box::new(CarryNarration(crate::narration::current()))
}

/// Install the lease hand-off's narration (once per process): from here on every lease's heartbeat thread runs with
/// the narration state of the thread that took the lease. Called by [`on_invocation`] (every command) and by the
/// in-process build before it goes quiet (`widths_gate::caught_quietly`).
pub fn carry_narration_into_leases() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| lease::carry_hand_offs_with(std::sync::Arc::new(narration_hand_off)));
}

fn start_daily_gc() {
    use std::process::{Command, Stdio};
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let mut gc = Command::new(exe);
    gc.args(["cache", "gc-daily"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // its own process group: a Ctrl-C meant for the command does not stop the GC halfway
    crate::platform::detach_process_group(&mut gc);
    // not waited for: the GC outlives this command
    let _ = gc.spawn();
}

fn ago(now: SystemTime, then: SystemTime) -> String {
    let secs = now.duration_since(then).map_or(0, |d| d.as_secs());
    match secs {
        0..3600 => "under an hour ago".to_string(),
        3600..172_800 => format!("{} hours ago", secs / 3600),
        _ => format!("{} days ago", secs / 86_400),
    }
}

/// The machine-wide section of `wj cache status`: every root, the total, the budget and free disk. Reads only.
pub fn print_machine_status() -> Result<()> {
    let Some(home) = index_home() else {
        return Ok(());
    };
    let now = machine::now();
    let (budget, configured) = budget(&home).map_err(|e| anyhow::anyhow!(e))?;
    let status = machine::status(&home, now);
    crate::nprintln!();
    crate::nprintln!(
        "{}",
        format!(
            "All wj cache roots on this machine ({})",
            status.roots.len()
        )
        .cyan()
        .bold()
    );
    for r in &status.roots {
        let mut notes = vec![format!("used {}", ago(now, r.last_use))];
        if !r.marked {
            notes.push("not marked as a wj cache root: only the cargo trees wj marked in it are collected; `wj cache gc --adopt` takes it whole if wj made it".to_string());
        }
        if r.in_use {
            notes.push("in use by a build".to_string());
        }
        if r.unmanaged_bytes > 0 {
            notes.push(format!(
                "plus {} not created by wj: reported only, never deleted",
                format_size(r.unmanaged_bytes)
            ));
        }
        crate::nprintln!(
            "  {:>10}  {}  ({})",
            format_size(r.bytes),
            r.path.display(),
            notes.join("; ")
        );
    }
    let source = if configured {
        "[cache] max_gib in ~/.wj/config.toml"
    } else {
        "default: the smaller of 10% of the disk and 50 GiB; set [cache] max_gib in ~/.wj/config.toml to change it"
    };
    crate::nprintln!("  total:   {}", format_size(status.total_bytes));
    crate::nprintln!("  budget:  {} ({source})", format_size(budget));
    let free = cargo_cache::disk_space(&home).map(|d| d.free_bytes);
    match free {
        Some(b) => crate::nprintln!(
            "  free:    {} on the disk holding the index",
            format_size(b)
        ),
        None => crate::nprintln!("  free:    (unknown)"),
    }
    if status.total_bytes > budget {
        crate::nprintln!(
            "  {}",
            "over budget: the daily GC (or `wj cache gc`) evicts least recently used roots first"
                .yellow()
        );
    }
    if let Some(w) = machine::low_disk_warning(free) {
        crate::nprintln!("{}", w.yellow());
    }
    Ok(())
}

fn print_report(report: &GcReport, budget: u64, dry_run: bool) {
    let (freed, removed, trimmed) = if dry_run {
        ("Would free", "would remove", "would trim")
    } else {
        ("Freed", "removed", "trimmed")
    };
    crate::nprintln!(
        "{} {} {} ({} roots, {} of {} budget)",
        if dry_run {
            "dry run:".yellow().bold()
        } else {
            "done".green().bold()
        },
        freed,
        format_size(report.freed),
        report.roots,
        format_size(report.total_after),
        format_size(budget)
    );
    for p in &report.removed_roots {
        crate::nprintln!("  {removed} {}", p.display());
    }
    for p in &report.trimmed_roots {
        crate::nprintln!("  {trimmed} {}", p.display());
    }
    for p in &report.in_use {
        crate::nprintln!("  in use, left alone: {}", p.display());
    }
    for p in &report.unmarked {
        crate::nprintln!(
            "  not marked as a wj cache root, left alone but for the cargo trees wj marked: {}",
            p.display()
        );
    }
    for m in &report.messages {
        crate::nprintln!("  {m}");
    }
}

/// The automatic GC (`wj cache gc-daily`, started detached by [`on_invocation`]): runs only when none ran within the
/// day, prints nothing, and cannot fail. A broken configuration file is logged and the default budget used.
pub fn execute_daily_gc() {
    let Some(home) = index_home() else { return };
    let now = machine::now();
    let budget = budget(&home).map(|(b, _)| b).unwrap_or_else(|e| {
        machine::index::log_line(
            &home,
            &format!(
                "{} gc: {e}; using the default budget",
                machine::index::secs(now)
            ),
        );
        machine::budget_bytes(None, cargo_cache::disk_space(&home).map(|d| d.total_bytes))
    });
    // the free space goes into the GC's log line, marked when the disk is low: the daily run's only voice
    let free_bytes = cargo_cache::disk_space(&home).map(|d| d.free_bytes);
    let _ = machine::daily(&GcOptions {
        free_bytes,
        ..GcOptions::new(&home, now, budget)
    });
}

/// `wj cache gc [--dry-run] [--adopt DIR]...`.
pub fn execute_gc(dry_run: bool, adopt: &[PathBuf]) -> Result<()> {
    let Some(home) = index_home() else {
        anyhow::bail!("no home directory is known, so there is no machine-wide cache index")
    };
    let now = machine::now();
    let (budget, _) = budget(&home).map_err(|e| anyhow::anyhow!(e))?;
    for root in adopt {
        match machine::adopt(&home, root, now).map_err(|e| anyhow::anyhow!("--adopt: {e}"))? {
            true => crate::nprintln!("  adopted {}", root.display()),
            false => crate::nprintln!("  already registered: {}", root.display()),
        }
    }
    let free_bytes = cargo_cache::disk_space(&home).map(|d| d.free_bytes);
    match machine::gc(&GcOptions {
        dry_run,
        free_bytes,
        ..GcOptions::new(&home, now, budget)
    }) {
        Gc::Ran(report) => print_report(&report, budget, dry_run),
        Gc::Busy | Gc::NotDue => crate::nprintln!(
            "{} another wj is collecting the cache right now",
            "busy".yellow()
        ),
    }
    if let Some(w) = machine::low_disk_warning(free_bytes) {
        crate::nprintln!("{}", w.yellow());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    /// The heartbeat threads the probe ran on: thread name, and whether narration was quiet there.
    type Seen = Arc<Mutex<Vec<(Option<String>, bool)>>>;

    /// The narration hand-off, noting the thread it runs on and that thread's narration state inside it.
    struct Probe {
        carried: Box<dyn lease::HandOff>,
        seen: Seen,
    }

    impl lease::HandOff for Probe {
        fn within(self: Box<Self>, work: Box<dyn FnOnce()>) {
            let Probe { carried, seen } = *self;
            carried.within(Box::new(move || {
                let name = std::thread::current().name().map(str::to_string);
                seen.lock()
                    .unwrap()
                    .push((name, crate::narration::is_quiet()));
                work()
            }))
        }
    }

    /// Take and give back a lease (quietly or not) with the narration hand-off behind the probe.
    fn heartbeat_threads_seen(quiet: bool) -> Vec<(Option<String>, bool)> {
        let tmp = tempfile::tempdir().unwrap();
        let seen: Seen = Arc::default();
        let noted = seen.clone();
        let hand_offs: lease::Capture = Arc::new(move || {
            Box::new(Probe {
                carried: narration_hand_off(),
                seen: noted.clone(),
            }) as Box<dyn lease::HandOff>
        });
        let take = || {
            lease::acquire_beating(
                tmp.path(),
                Duration::from_millis(5),
                Some(hand_offs.clone()),
            )
        };
        let held = if quiet {
            crate::narration::quietly(take)
        } else {
            take()
        };
        // giving the lease back joins its heartbeat thread, whose note is written before its first beat
        drop(held.expect("the lease"));
        let notes = seen.lock().unwrap().clone();
        notes
    }

    /// The lease hand-off goes through the hook and carries the taker's narration state: a lease taken inside a
    /// quiet build beats on a quiet thread, and one taken loudly on a loud one (the control that shows the probe
    /// reads the real state).
    #[test]
    fn a_lease_heartbeat_runs_with_the_narration_state_of_the_thread_that_took_it() {
        let lease_thread = Some("wj-cache-lease".to_string());
        assert_eq!(
            heartbeat_threads_seen(true),
            [(lease_thread.clone(), true)],
            "a lease taken in a quiet build: its heartbeat thread must run inside the hand-off, quiet"
        );
        assert_eq!(
            heartbeat_threads_seen(false),
            [(lease_thread, false)],
            "a lease taken loudly: its heartbeat thread must run inside the hand-off, loud"
        );
        assert!(!crate::narration::is_quiet(), "the quiet scope leaked out");
    }

    /// What every command installs carries the taker's narration state to another thread, and no further.
    #[test]
    fn the_installed_lease_hand_off_carries_narration() {
        carry_narration_into_leases();
        let capture = lease::installed().expect("the narration hand-off is installed");
        let carried = crate::narration::quietly(|| capture());
        let seen = std::thread::spawn(move || {
            let inside = Arc::new(Mutex::new(None));
            let noted = inside.clone();
            carried.within(Box::new(move || {
                *noted.lock().unwrap() = Some(crate::narration::is_quiet())
            }));
            let quiet_inside = *inside.lock().unwrap();
            (quiet_inside, crate::narration::is_quiet())
        })
        .join()
        .unwrap();
        assert_eq!(seen, (Some(true), false));
    }
}
