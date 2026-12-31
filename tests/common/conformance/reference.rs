//! What a program is expected to print: the interpreter's output, once the independent oracle has confirmed it.
//!
//! The interpreter runs each (program, seed) once and every backend is compared with that run. Before its output counts,
//! it has to match the program's independent oracle (`oracle.rs`). Where the two disagree the interpreter is wrong or
//! the oracle is, and until that is settled the oracle stays the expectation: a mistake in the interpreter shows up as
//! the interpreter's own failure and never as what every backend has to reproduce. A program that no oracle covers says
//! so (`// reference: interpreter`).

use super::backends::{run_interpreter_with, Outcome};
use super::compare::{first_divergence, StderrClass, Trace};
use super::oracle;
use super::program::Program;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Basis {
    /// The interpreter's output, equal to the independent oracle's.
    Confirmed,
    /// The interpreter's output; the program has no independent oracle and says so.
    InterpreterAlone,
    /// The oracle's output, because the interpreter does not match it (the text says how).
    Oracle(String),
}

#[derive(Debug, Clone)]
pub struct Reference {
    pub trace: Trace,
    pub basis: Basis,
}

impl Reference {
    /// Whose output `trace` is, for a divergence report.
    pub fn voice(&self) -> &'static str {
        if matches!(self.basis, Basis::Oracle(_)) {
            "oracle"
        } else {
            "interpreter"
        }
    }
}

/// `wj run` prints its check report ("error[W0003] explicit .iter() call") on the stderr the program then writes to. The
/// backends print theirs while building, so on a run that ended well the word "error" says nothing about the program;
/// what the program itself has to write there is declared (`// stderr:` lines) and checked line by line.
pub fn without_check_report(t: Trace) -> Trace {
    let stderr_class = if t.exit == 0 && t.stderr_class == StderrClass::Other {
        StderrClass::Clean
    } else {
        t.stderr_class
    };
    Trace { stderr_class, ..t }
}

/// Decide the expectation from the independent oracle (`None`: the program has none) and one interpreter run.
pub fn resolve(
    p: &Program,
    oracle: Option<Trace>,
    interpreter: Outcome,
) -> Result<Reference, String> {
    let run = match interpreter {
        Outcome::BuildFailed(e) => Err(e),
        Outcome::Ran(t, exec) => match p.stderr.check(&exec.stderr) {
            Some(why) => Err(format!("stderr stream: {why}")),
            None => Ok(without_check_report(t)),
        },
    };
    match (oracle, run) {
        (Some(o), Ok(t)) => Ok(match first_divergence(&o, &t) {
            None => Reference {
                trace: t,
                basis: Basis::Confirmed,
            },
            Some(d) => Reference {
                trace: o,
                basis: Basis::Oracle(d),
            },
        }),
        (Some(o), Err(e)) => Ok(Reference {
            trace: o,
            basis: Basis::Oracle(e),
        }),
        (None, Ok(t)) => {
            // no oracle for the output, but the program still declares its exit status (`// exit:`, else 0): a refusal or
            // a crash of the interpreter is never an expectation
            let declared = Trace::from_expect(t.lines.clone(), p.expect_exit);
            if let Some(d) = first_divergence(&declared, &t) {
                return Err(format!(
                    "the interpreter is the only reference and does not end as declared: {d}"
                ));
            }
            if t.lines.is_empty() {
                return Err("the interpreter is the only reference and prints nothing, so there is nothing to compare".into());
            }
            Ok(Reference {
                trace: t,
                basis: Basis::InterpreterAlone,
            })
        }
        (None, Err(e)) => Err(format!(
            "the interpreter is the only reference and did not run: {e}"
        )),
    }
}

type Cell = Arc<OnceLock<Result<Reference, String>>>;

/// The references of a test run: each (program, seed) is interpreted once, whichever backend asks first.
pub struct References {
    wj: PathBuf,
    work_root: PathBuf,
    cells: Mutex<HashMap<(PathBuf, u64), Cell>>,
}

impl References {
    pub fn new(wj: &Path, work_root: &Path) -> References {
        References {
            wj: wj.to_path_buf(),
            work_root: work_root.to_path_buf(),
            cells: Mutex::new(HashMap::new()),
        }
    }

    pub fn wj(&self) -> &Path {
        &self.wj
    }

    pub fn get(&self, p: &Program, seed: u64) -> Result<Reference, String> {
        let cell = self
            .cells
            .lock()
            .unwrap()
            .entry((p.path.clone(), seed))
            .or_default()
            .clone();
        cell.get_or_init(|| {
            let oracle = oracle::independent(p, seed)?;
            let work = self.work_root.join(format!("{}_reference_{seed}", p.name));
            std::fs::create_dir_all(&work).map_err(|e| e.to_string())?;
            resolve(
                p,
                oracle,
                run_interpreter_with(&self.wj, &work, &p.source_for(seed), &p.allow),
            )
        })
        .clone()
    }

    /// How many expectations so far rest on what.
    pub fn summary(&self) -> String {
        let (mut confirmed, mut alone, mut oracle, mut none) = (0, 0, 0, 0);
        for cell in self.cells.lock().unwrap().values() {
            match cell.get() {
                Some(Ok(r)) => match r.basis {
                    Basis::Confirmed => confirmed += 1,
                    Basis::InterpreterAlone => alone += 1,
                    Basis::Oracle(_) => oracle += 1,
                },
                _ => none += 1,
            }
        }
        format!("reference: interpreter confirmed by an oracle {confirmed}, interpreter alone {alone}, oracle because the interpreter differs {oracle}, none {none}")
    }
}

#[cfg(test)]
mod tests {
    use super::super::exec::Exec;
    use super::super::program::StderrExpect;
    use super::*;

    fn program(interpreter_only: bool, expect: &[&str], exit: i32) -> Program {
        Program {
            name: "p".into(),
            path: PathBuf::from("p.wj"),
            template: String::new(),
            seeds: vec![0],
            known_expect: expect.iter().map(|s| s.to_string()).collect(),
            expect_exit: exit,
            has_ref: false,
            seeded: false,
            stderr: StderrExpect::default(),
            allow: vec![],
            interpreter_only,
        }
    }

    fn ran(stdout: &str, code: i32, stderr: &str) -> Outcome {
        let exec = Exec {
            stdout: stdout.into(),
            stderr: stderr.into(),
            code,
            timed_out: false,
            elapsed: Default::default(),
        };
        Outcome::Ran(Trace::from_stdout(stdout, code, stderr), exec)
    }

    fn decide(p: &Program, interpreter: Outcome) -> Result<Reference, String> {
        resolve(p, oracle::independent(p, 0)?, interpreter)
    }

    #[test]
    fn a_confirmed_interpreter_is_the_reference() {
        let r = decide(&program(false, &["7"], 0), ran("7\n", 0, "")).unwrap();
        assert_eq!(
            (r.basis.clone(), r.voice(), r.trace.lines),
            (Basis::Confirmed, "interpreter", vec!["7".to_string()])
        );
    }

    #[test]
    fn a_wrong_interpreter_never_replaces_the_oracle() {
        let p = program(false, &["7"], 0);
        for wrong in [
            ran("8\n", 0, ""),
            ran("7\n", 101, "panicked"),
            ran("", 2, "unsupported"),
            Outcome::BuildFailed("timed out".into()),
        ] {
            let r = decide(&p, wrong).unwrap();
            assert!(matches!(r.basis, Basis::Oracle(_)), "{r:?}");
            assert_eq!(
                (r.voice(), r.trace.lines, r.trace.exit),
                ("oracle", vec!["7".to_string()], 0)
            );
        }
    }

    #[test]
    fn without_an_oracle_the_program_has_to_name_the_interpreter() {
        let r = decide(&program(true, &[], 0), ran("7\n", 0, "")).unwrap();
        assert_eq!(
            (r.basis, r.trace.lines),
            (Basis::InterpreterAlone, vec!["7".to_string()])
        );
        assert!(decide(&program(false, &[], 0), ran("7\n", 0, ""))
            .unwrap_err()
            .contains("no oracle"));
        assert!(decide(&program(true, &["7"], 0), ran("7\n", 0, ""))
            .unwrap_err()
            .contains("delete that line"));
    }

    #[test]
    fn a_refusal_or_a_crash_of_the_interpreter_is_never_an_expectation() {
        let p = program(true, &[], 0);
        assert!(decide(&p, ran("7\n", 101, "panicked"))
            .unwrap_err()
            .contains("exit status 0 vs 101"));
        assert!(decide(&p, ran("", 2, "error: unsupported")).is_err());
        assert!(decide(&p, Outcome::BuildFailed("timed out".into()))
            .unwrap_err()
            .contains("timed out"));
        assert!(decide(&p, ran("", 0, ""))
            .unwrap_err()
            .contains("prints nothing"));
        // a program that is meant to panic declares it
        assert!(decide(&program(true, &[], 101), ran("7\n", 101, "panicked")).is_ok());
    }

    #[test]
    fn a_lint_on_stderr_is_not_the_programs_error() {
        let p = program(false, &["7"], 0);
        assert_eq!(
            decide(&p, ran("7\n", 0, "error[W0003] explicit .iter() call"))
                .unwrap()
                .basis,
            Basis::Confirmed
        );
        // a panic text or a failing exit status still counts
        assert!(matches!(
            decide(&p, ran("7\n", 0, "thread 'main' panicked"))
                .unwrap()
                .basis,
            Basis::Oracle(_)
        ));
        assert!(matches!(
            decide(&p, ran("7\n", 1, "error: no")).unwrap().basis,
            Basis::Oracle(_)
        ));
    }

    #[test]
    fn the_interpreter_answers_for_its_stderr_too() {
        let mut p = program(false, &["7"], 0);
        p.stderr.has.push("seen".into());
        assert_eq!(
            decide(&p, ran("7\n", 0, "seen")).unwrap().basis,
            Basis::Confirmed
        );
        assert!(matches!(
            decide(&p, ran("7\n", 0, "")).unwrap().basis,
            Basis::Oracle(_)
        ));
    }
}
