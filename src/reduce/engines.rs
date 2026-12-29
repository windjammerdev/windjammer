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

/// Runs a child process with a timeout; the seam that lets tests script every exit status.
pub trait Exec: Send + Sync {
    fn exec(&self, cmd: Command, timeout: Duration) -> proc::Captured;
}

/// Spawns real processes.
pub struct ProcExec;

impl Exec for ProcExec {
    fn exec(&self, cmd: Command, timeout: Duration) -> proc::Captured {
        proc::run(cmd, timeout)
    }
}

/// The real engines: `wj run --interpret`, and `wj build` + `cargo build` + run of the built binary.
pub type RealEngines = Engines<ProcExec>;

pub struct Engines<E: Exec> {
    pub exec: E,
}

impl RealEngines {
    pub fn real() -> RealEngines {
        Engines { exec: ProcExec }
    }
}

impl<E: Exec> EnginePair for Engines<E> {
    fn run_both(&self, job: &EngineJob) -> (EngineRun, EngineRun) {
        (self.interpreted(job), self.compiled(job))
    }
}

/// The interpreter's command. Both engines run in the candidate directory, and the interpreter's
/// capability gate is off so that a grant the compiled binary never sees cannot read as a divergence.
pub fn interpret_command(job: &EngineJob) -> Command {
    let mut c = Command::new(job.wj_bin);
    c.arg("run")
        .arg(job.src)
        .arg("--interpret")
        .args(["--caps", "off"])
        .current_dir(job.src);
    c
}

fn cargo_build_command(job: &EngineJob) -> Command {
    let mut cb = Command::new("cargo");
    cb.args(["build", "--quiet", "--message-format=json"])
        .current_dir(job.out)
        .env("CARGO_TARGET_DIR", target_dir(job));
    cb
}

fn target_dir(job: &EngineJob) -> PathBuf {
    job.target_base.join(format!("reduce-w{}", job.worker))
}

/// The built executable named by cargo's JSON messages.
fn built_executable(cargo_stdout: &str) -> Option<PathBuf> {
    cargo_stdout.lines().find_map(|l| {
        let v: serde_json::Value = serde_json::from_str(l).ok()?;
        if v["reason"] != "compiler-artifact" {
            return None;
        }
        v["executable"].as_str().map(PathBuf::from)
    })
}

impl<E: Exec> Engines<E> {
    fn interpreted(&self, job: &EngineJob) -> EngineRun {
        finished(self.exec.exec(interpret_command(job), job.timeout))
    }

    fn compiled(&self, job: &EngineJob) -> EngineRun {
        let mut b = Command::new(job.wj_bin);
        b.arg("build")
            .arg(job.src)
            .arg("--no-cargo")
            .arg("--no-lint")
            .arg("-o")
            .arg(job.out);
        if !self.exec.exec(b, job.timeout).success() {
            return EngineRun::Unavailable;
        }
        let built = self.exec.exec(cargo_build_command(job), job.timeout);
        if !built.success() {
            return EngineRun::Unavailable;
        }
        let Some(exe) = built_executable(&built.stdout) else {
            return EngineRun::Unavailable;
        };
        let mut run = Command::new(exe);
        run.current_dir(job.src);
        finished(self.exec.exec(run, job.timeout))
    }
}

/// Exit statuses by which the interpreter refuses to run a program: 2 unsupported, 126 capability
/// denied, 124 limit, 127 could not start. The program never ran, so there is nothing to compare.
const REFUSAL_CODES: [i32; 4] = [2, 124, 126, 127];

pub fn finished(r: proc::Captured) -> EngineRun {
    if r.timed_out || r.code.is_some_and(|c| REFUSAL_CODES.contains(&c)) {
        return EngineRun::Unavailable;
    }
    EngineRun::from_exit(r.stdout, r.code, r.signaled)
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::sync::Mutex;

    fn cap(code: Option<i32>, stdout: &str) -> proc::Captured {
        proc::Captured {
            code,
            stdout: stdout.into(),
            ..Default::default()
        }
    }

    /// Scripted child processes: pops one answer per command and records the commands.
    struct Script {
        answers: Mutex<Vec<proc::Captured>>,
        seen: Mutex<Vec<(String, Vec<String>)>>,
    }

    impl Script {
        fn new(mut answers: Vec<proc::Captured>) -> Script {
            answers.reverse();
            Script {
                answers: Mutex::new(answers),
                seen: Mutex::new(Vec::new()),
            }
        }
    }

    impl Exec for Script {
        fn exec(&self, cmd: Command, _t: Duration) -> proc::Captured {
            let args = cmd
                .get_args()
                .map(|a| a.to_string_lossy().into_owned())
                .collect();
            self.seen
                .lock()
                .unwrap()
                .push((cmd.get_program().to_string_lossy().into_owned(), args));
            self.answers.lock().unwrap().pop().unwrap_or_default()
        }
    }

    fn job(p: &Path) -> EngineJob<'_> {
        EngineJob {
            src: p,
            out: p,
            worker: 0,
            timeout: Duration::from_secs(1),
            wj_bin: Path::new("wj"),
            target_base: p,
        }
    }

    const ARTIFACT: &str = r#"{"reason":"compiler-artifact","executable":"/t/prog"}"#;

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

    #[test]
    fn every_refusal_exit_is_unavailable() {
        for code in [2, 124, 126, 127] {
            assert_eq!(
                finished(cap(Some(code), "x")),
                EngineRun::Unavailable,
                "{code}"
            );
        }
        assert_eq!(finished(cap(Some(3), "x")), ran("x", 3));
        assert_eq!(finished(cap(Some(0), "x")), ran("x", 0));
        let t = proc::Captured {
            timed_out: true,
            code: Some(0),
            ..Default::default()
        };
        assert_eq!(finished(t), EngineRun::Unavailable);
    }

    #[test]
    fn a_refused_interpreter_never_diverges_from_a_clean_compiled_run() {
        let (i, c) = (finished(cap(Some(126), "")), ran("", 0));
        assert!(!disagree(&i, &c));
    }

    #[test]
    fn from_exit_flags_panics() {
        assert!(matches!(
            EngineRun::from_exit(String::new(), Some(101), false),
            EngineRun::Ran { panicked: true, .. }
        ));
        assert!(matches!(
            EngineRun::from_exit(String::new(), None, true),
            EngineRun::Ran { panicked: true, .. }
        ));
        assert!(matches!(
            EngineRun::from_exit(String::new(), Some(1), false),
            EngineRun::Ran {
                panicked: false,
                ..
            }
        ));
        // equal exit status, different panic flag: still a disagreement
        let a = EngineRun::Ran {
            stdout: "a".into(),
            code: Some(1),
            panicked: true,
        };
        let b = EngineRun::Ran {
            stdout: "a".into(),
            code: Some(1),
            panicked: false,
        };
        assert!(disagree(&a, &b));
    }

    #[test]
    fn the_interpreter_runs_interpreted_with_caps_off_in_the_candidate_dir() {
        let p = Path::new("/cand");
        let e = Engines {
            exec: Script::new(vec![cap(Some(0), "ok"), cap(Some(1), "")]),
        };
        let _ = e.run_both(&job(p));
        let seen = e.exec.seen.lock().unwrap();
        let (prog, args) = &seen[0];
        assert_eq!(prog, "wj");
        assert_eq!(args, &["run", "/cand", "--interpret", "--caps", "off"]);
    }

    #[test]
    fn a_failed_wj_build_or_cargo_build_is_unavailable() {
        let p = Path::new("/cand");
        let wj_fails = Engines {
            exec: Script::new(vec![cap(Some(0), "ok"), cap(Some(1), "")]),
        };
        assert_eq!(wj_fails.run_both(&job(p)).1, EngineRun::Unavailable);
        let cargo_fails = Engines {
            exec: Script::new(vec![
                cap(Some(0), "ok"),
                cap(Some(0), ""),
                cap(Some(101), ARTIFACT),
            ]),
        };
        assert_eq!(cargo_fails.run_both(&job(p)).1, EngineRun::Unavailable);
        let no_exe = Engines {
            exec: Script::new(vec![
                cap(Some(0), "ok"),
                cap(Some(0), ""),
                cap(Some(0), "{}"),
            ]),
        };
        assert_eq!(no_exe.run_both(&job(p)).1, EngineRun::Unavailable);
    }

    #[test]
    fn the_compiled_side_runs_the_built_binary_not_cargo_run() {
        let p = Path::new("/cand");
        let e = Engines {
            exec: Script::new(vec![
                cap(Some(0), "ok"),
                cap(Some(0), ""),
                cap(Some(0), ARTIFACT),
                cap(Some(101), "boom"),
            ]),
        };
        let (i, c) = e.run_both(&job(p));
        assert_eq!(i, ran("ok", 0));
        assert_eq!(c, ran("boom", 101));
        let seen = e.exec.seen.lock().unwrap();
        assert_eq!(seen[3].0, "/t/prog");
    }
}
