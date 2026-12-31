//! The warm edit-run loop (docs/design/interpreter-primary-readiness.md, R4): edit one source file, run the interpreted
//! suite again. A 24-file program must do it within `BUDGET`, the 1.0 s R4 allows.
//!
//! Measured in optimized builds as CPU seconds (user + system, all threads) of the run, the least of `RUNS` after one that
//! warms the disk caches. A run on a machine with a free core takes no longer than its CPU time, and another program's
//! load does not change it much, so a budget on it holds the loop to the same second without failing on a busy machine.
//! Measured on a program written here (`program`), so it runs everywhere, and on the `wj-sync` package readiness measures
//! when the ecosystem is checked out. That the hot calls of such a suite are compiled once is a count no machine changes:
//! `importcall` and `fieldrecv` in `interpreter_fast_paths_test.rs`.

/// The budget (optimized builds only: a debug `wj` is many times slower and says nothing about it). Unix only: the CPU
/// time of a run is read with `getrusage`, which other systems do not have.
#[cfg(all(unix, not(debug_assertions)))]
mod timed {
    use std::path::{Path, PathBuf};
    use std::process::Command;

    const WJ: &str = env!("CARGO_BIN_EXE_wj");
    /// Seconds, as `scripts/readiness/r4.py::LOOP_TARGET_S`.
    const BUDGET: f64 = 1.0;
    const RUNS: usize = 4;
    /// Source and test files of the program written here, as many as `wj-sync` has.
    const FILES: usize = 24;

    fn write(path: PathBuf, text: String) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    /// A package of `FILES` files whose tests spend their time where a library's do: long loops that call small functions
    /// of other modules, which work on a lock, an atomic counter and a list behind a struct's fields.
    fn program(dir: &Path) {
        write(
            dir.join("wj.toml"),
            "[package]\nname = \"loops\"\nversion = \"0.1.0\"\n".into(),
        );
        let modules = FILES / 3;
        let mut lib = String::new();
        for k in 0..modules {
            lib.push_str(&format!("pub mod part{k}\npub use part{k}::Cell{k}\npub use part{k}::cell{k}\npub use part{k}::add{k}\npub use part{k}::hit{k}\npub use part{k}::read{k}\n"));
            write(
                dir.join(format!("src/part{k}.wj")),
                format!(
                    r#"use std::sync::atomic::{{AtomicI64, Ordering}}
    use std::sync::{{Arc, Mutex}}

    pub struct Cell{k} {{ sum: Arc<Mutex<int>>, hits: Arc<AtomicI64>, last: Vec<int> }}

    pub fn cell{k}() -> Cell{k} {{
        Cell{k} {{ sum: Arc::new(Mutex::new(0)), hits: Arc::new(AtomicI64::new(0)), last: [{k}] }}
    }}

    pub fn add{k}(c: Cell{k}, by: int) {{
        match c.sum.lock() {{
            Ok(mut g) => {{
                *g = *g + by
            }}
            Err(_) => {{}}
        }}
    }}

    pub fn hit{k}(c: Cell{k}) {{
        c.hits.fetch_add(1, Ordering::Relaxed)
    }}

    pub fn read{k}(c: Cell{k}) -> int {{
        match c.sum.lock() {{
            Ok(g) => *g + c.hits.load(Ordering::Relaxed) + c.last.len() as int,
            Err(_) => 0,
        }}
    }}
    "#
                ),
            );
        }
        write(dir.join("src/lib.wj"), lib);
        for t in 0..FILES - modules - 1 {
            let k = t % modules;
            write(
                dir.join(format!("tests/part{t}_test.wj")),
                format!(
                    "use crate::add{k}\nuse crate::cell{k}\nuse crate::hit{k}\nuse crate::read{k}\n\n@test\nfn test_sum_{t}() {{\n    let c = cell{k}()\n    let mut i: int = 0\n    while i < 20_000 {{\n        add{k}(c, 2)\n        hit{k}(c)\n        i = i + 1\n    }}\n    assert_eq(read{k}(c), 60_001)\n}}\n"
                ),
            );
        }
    }

    fn wj_files(dir: &Path) -> Vec<PathBuf> {
        let mut out = Vec::new();
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                out.extend(wj_files(&p));
            } else if p.extension().is_some_and(|x| x == "wj") {
                out.push(p);
            }
        }
        out.sort();
        out
    }

    fn copy(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).unwrap();
        for e in std::fs::read_dir(from).unwrap().flatten() {
            let (p, name) = (e.path(), e.file_name());
            if ["build", "target", ".git"].iter().any(|n| name == *n) {
                continue;
            }
            if p.is_dir() {
                copy(&p, &to.join(&name));
            } else {
                std::fs::copy(&p, to.join(&name)).unwrap();
            }
        }
    }

    /// CPU seconds (user + system) of every child process this test has waited for.
    fn children_cpu() -> f64 {
        // SAFETY: `getrusage` only writes the struct it is given
        let mut u: libc::rusage = unsafe { std::mem::zeroed() };
        assert_eq!(unsafe { libc::getrusage(libc::RUSAGE_CHILDREN, &mut u) }, 0);
        let secs = |t: libc::timeval| t.tv_sec as f64 + t.tv_usec as f64 / 1e6;
        secs(u.ru_utime) + secs(u.ru_stime)
    }

    /// `RUSAGE_CHILDREN` counts every child the test process has waited for, so a run of one test
    /// would also count the runs of another test that end inside its window. Only one test runs
    /// its children at a time.
    static CHILDREN: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// Edit the last source file of `dir` that is no test, then run its interpreted suite, as `r4.py::warm_loop` does.
    /// The least CPU time of the runs after the first.
    fn warm_loop(dir: &Path) -> f64 {
        let _one_at_a_time = CHILDREN.lock().unwrap_or_else(|e| e.into_inner());
        let edited = wj_files(dir)
            .into_iter()
            .rfind(|p| !p.to_string_lossy().ends_with("_test.wj"))
            .expect("a source file");
        let mut least = f64::MAX;
        for k in 0..=RUNS {
            let text = std::fs::read_to_string(&edited).unwrap();
            std::fs::write(&edited, format!("{text}\n// edit {k}\n")).unwrap();
            let before = children_cpu();
            let o = Command::new(WJ)
                .args(["test", "--interpret"])
                .arg(dir)
                .current_dir(dir)
                .output()
                .expect("run wj");
            let cpu = children_cpu() - before;
            assert!(
                o.status.success(),
                "{}\n{}",
                String::from_utf8_lossy(&o.stdout),
                String::from_utf8_lossy(&o.stderr)
            );
            assert!(cpu > 0.0, "the run took no CPU time");
            if k > 0 {
                least = least.min(cpu);
            }
        }
        least
    }

    fn ecosystem() -> Option<PathBuf> {
        let dir = match std::env::var("WJ_ECOSYSTEM") {
            Ok(d) if !d.is_empty() => PathBuf::from(d),
            _ => PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("windjammer-ecosystem"),
        };
        if dir.join("packages").is_dir() {
            return Some(dir);
        }
        let require =
            std::env::var("WJ_REQUIRE_TOOLCHAINS").is_ok_and(|v| !v.is_empty() && v != "0");
        assert!(!require, "windjammer-ecosystem is not available (set WJ_ECOSYSTEM) and WJ_REQUIRE_TOOLCHAINS is set");
        eprintln!("SKIPPED: windjammer-ecosystem is not available (set WJ_ECOSYSTEM)");
        None
    }

    #[test]
    fn the_warm_edit_run_loop_of_a_24_file_program_fits_the_budget() {
        let t = tempfile::tempdir().unwrap();
        program(t.path());
        assert_eq!(wj_files(t.path()).len(), FILES);
        let took = warm_loop(t.path());
        println!("warm loop, program written here: {took:.2} s of CPU time");
        assert!(
            took <= BUDGET,
            "the warm loop took {took:.2} s of CPU time, over the {BUDGET} s budget"
        );
    }

    #[test]
    fn the_warm_edit_run_loop_of_wj_sync_fits_the_budget() {
        let Some(eco) = ecosystem() else { return };
        let t = tempfile::tempdir().unwrap();
        copy(&eco.join("packages/wj-sync"), t.path());
        let took = warm_loop(t.path());
        println!("warm loop, wj-sync: {took:.2} s of CPU time");
        assert!(
            took <= BUDGET,
            "the warm loop of wj-sync took {took:.2} s of CPU time, over the {BUDGET} s budget"
        );
    }
}
