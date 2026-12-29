//! Differential oracle: the interpreter and the compiled build run the same candidate and are
//! compared by structured results (stdout bytes, exit status, panic presence). Build or parse
//! failures are decided by exit status, never by matching message text.

use super::proc;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

/// What one engine did with a candidate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EngineRun {
    /// The engine could not build or parse the candidate, timed out, or could not start: no verdict.
    Unavailable,
    /// The program ran to an exit.
    Ran {
        stdout: String,
        code: Option<i32>,
        panicked: bool,
    },
}

impl EngineRun {
    /// A finished process: a panic is exit status 101 or death by signal.
    pub fn from_exit(stdout: String, code: Option<i32>, signaled: bool) -> EngineRun {
        EngineRun::Ran {
            stdout,
            code,
            panicked: signaled || code == Some(101),
        }
    }
}

/// The two engines disagree: both ran, and stdout, exit status or panic presence differs.
pub fn disagree(interpreted: &EngineRun, compiled: &EngineRun) -> bool {
    match (interpreted, compiled) {
        (
            EngineRun::Ran {
                stdout: so,
                code: co,
                panicked: po,
            },
            EngineRun::Ran {
                stdout: sc,
                code: cc,
                panicked: pc,
            },
        ) => so != sc || co != cc || po != pc,
        _ => false,
    }
}

/// Where one candidate lives and how to run it.
pub struct EngineJob<'a> {
    /// Directory holding the candidate's `.wj` files.
    pub src: &'a Path,
    /// Scratch directory for generated Rust.
    pub out: &'a Path,
    pub worker: usize,
    pub timeout: Duration,
    pub wj_bin: &'a Path,
    /// Cargo target directories live under here, one per worker.
    pub target_base: &'a Path,
}

/// Runs a candidate under both engines. The seam tests replace with a fake pair.
pub trait EnginePair: Send + Sync {
    /// `(interpreted, compiled)`.
    fn run_both(&self, job: &EngineJob) -> (EngineRun, EngineRun);
}

/// The real engines: `wj run --interpret`, and `wj build` + `cargo build` + run of the binary.
pub struct RealEngines;

impl EnginePair for RealEngines {
    fn run_both(&self, job: &EngineJob) -> (EngineRun, EngineRun) {
        (interpreted(job), compiled(job))
    }
}

fn interpreted(job: &EngineJob) -> EngineRun {
    let mut c = Command::new(job.wj_bin);
    c.arg("run").arg(job.src).arg("--interpret");
    finished(proc::run(c, job.timeout))
}

fn compiled(job: &EngineJob) -> EngineRun {
    let mut b = Command::new(job.wj_bin);
    b.arg("build")
        .arg(job.src)
        .arg("--no-cargo")
        .arg("--no-lint")
        .arg("-o")
        .arg(job.out);
    if !proc::run(b, job.timeout).success() {
        return EngineRun::Unavailable;
    }
    let target: PathBuf = job.target_base.join(format!("reduce-w{}", job.worker));
    let mut cb = Command::new("cargo");
    cb.args(["build", "--quiet"])
        .current_dir(job.out)
        .env("CARGO_TARGET_DIR", &target);
    if !proc::run(cb, job.timeout).success() {
        return EngineRun::Unavailable;
    }
    let mut run = Command::new("cargo");
    run.args(["run", "--quiet"])
        .current_dir(job.out)
        .env("CARGO_TARGET_DIR", &target);
    finished(proc::run(run, job.timeout))
}

fn finished(r: proc::Captured) -> EngineRun {
    // 127 is "could not start"; the interpreter refuses programs `wj check` rejects with exit 1 and
    // no output, which the reducer's validity filter already excludes before any oracle runs.
    if r.timed_out || r.code == Some(127) {
        return EngineRun::Unavailable;
    }
    EngineRun::from_exit(r.stdout, r.code, r.signaled)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ran(out: &str, code: i32) -> EngineRun {
        EngineRun::from_exit(out.into(), Some(code), false)
    }

    #[test]
    fn disagreement_is_stdout_exit_or_panic() {
        assert!(!disagree(&ran("a", 0), &ran("a", 0)));
        assert!(disagree(&ran("a", 0), &ran("b", 0)));
        assert!(disagree(&ran("a", 0), &ran("a", 3)));
        // same stdout, one side panics
        assert!(disagree(&ran("a", 0), &ran("a", 101)));
        let sig = EngineRun::from_exit("a".into(), None, true);
        assert!(disagree(&ran("a", 0), &sig));
    }

    #[test]
    fn a_missing_side_is_never_a_disagreement() {
        assert!(!disagree(&EngineRun::Unavailable, &ran("a", 0)));
        assert!(!disagree(&ran("a", 0), &EngineRun::Unavailable));
        assert!(!disagree(&EngineRun::Unavailable, &EngineRun::Unavailable));
    }
}
