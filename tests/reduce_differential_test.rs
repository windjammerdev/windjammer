//! `wj reduce --oracle engines-disagree`: differential shrinking. A fake engine pair stands in for
//! the interpreter and the compiled build, so these tests need no rustc. The fake diverges only
//! on the planted construct, which the reducer must keep and everything else it must remove.

#[path = "common/reduce_fixtures.rs"]
mod fx;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use windjammer::reduce::engines::{EngineJob, EnginePair, EngineRun};
use windjammer::reduce::{run, Oracle, ReduceOptions};

fn has_plant(src: &Path) -> bool {
    fx::read_tree(src)
        .iter()
        .any(|(_, t)| t.contains("* 7919") || t.contains("*7919"))
}

/// The interpreter prints `ok`; the "compiled" side prints `ok` unless the plant is present.
struct Fake {
    compiled_builds: bool,
}

impl EnginePair for Fake {
    fn run_both(&self, job: &EngineJob) -> (EngineRun, EngineRun) {
        let interp = EngineRun::from_exit("ok\n".into(), Some(0), false);
        if !self.compiled_builds {
            return (interp, EngineRun::Unavailable);
        }
        let out = if has_plant(job.src) {
            "wrong\n"
        } else {
            "ok\n"
        };
        (interp, EngineRun::from_exit(out.into(), Some(0), false))
    }
}

fn opts(src: &Path, out: &Path, fake: Fake) -> ReduceOptions {
    ReduceOptions {
        input: src.to_path_buf(),
        oracle: Oracle::Engines(Arc::new(fake)),
        out: out.to_path_buf(),
        jobs: 2,
        seed: 3,
        max_steps: 100_000,
        time_budget: Duration::from_secs(600),
        candidate_timeout: Duration::from_secs(60),
        keep_names: false,
        wj_bin: fx::wj(),
        target_base: None,
        verbose: false,
    }
}

#[test]
fn shrinks_a_planted_divergence_to_its_construct() {
    let d = tempfile::tempdir().unwrap();
    let (src, out) = (d.path().join("src"), d.path().join("out"));
    fx::write_program(&src, &fx::synthetic_program(30, Some(11)));
    let o = run(&opts(
        &src,
        &out,
        Fake {
            compiled_builds: true,
        },
    ))
    .unwrap();
    assert_eq!(o.files_after, 1, "{o:?}");
    assert!(o.lines_after <= 8, "{o:?}");
    assert!(has_plant(&out), "the diverging construct was dropped");
}

#[test]
fn agreeing_engines_are_not_interesting() {
    let d = tempfile::tempdir().unwrap();
    let (src, out) = (d.path().join("src"), d.path().join("out"));
    fx::write_program(&src, &fx::synthetic_program(6, None));
    let e = run(&opts(
        &src,
        &out,
        Fake {
            compiled_builds: true,
        },
    ))
    .unwrap_err();
    assert!(e.to_string().contains("does not hold"), "{e}");
}

#[test]
fn a_side_that_cannot_build_is_not_interesting() {
    let d = tempfile::tempdir().unwrap();
    let (src, out) = (d.path().join("src"), d.path().join("out"));
    fx::write_program(&src, &fx::synthetic_program(6, Some(2)));
    let e = run(&opts(
        &src,
        &out,
        Fake {
            compiled_builds: false,
        },
    ))
    .unwrap_err();
    assert!(e.to_string().contains("does not hold"), "{e}");
}
