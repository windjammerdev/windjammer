//! Method calls whose receiver's type the Rust backend does not know: their number may only fall.
//!
//! `x.collect()` names the method of `x`'s type. When that type is not known the backend decides nothing: it prints the
//! call as it is written and rustc finds the method by the real type. Once the compiler types every receiver, a call left
//! over is refused. Until then the calls are counted here, over the programs of this repository: each is built with
//! `wj build --no-cargo`, which reports them (`WJ_UNKNOWN_RECEIVERS=<file>`, `src/debug_env.rs`).
//!
//! `docs/unknown-receivers.toml` holds one CEILING per directory: measured must stay `<=` it. A new program that needs a
//! call the compiler cannot type yet raises its row on purpose (`# ratchet-raise <value>: <reason>`,
//! `tests/ratchet_guard_test.rs`); `scripts/ratchet-tighten.sh` lowers the rows after an improvement.

#![allow(clippy::duplicate_mod)]

#[path = "common/arch_scan.rs"]
mod arch_scan;
#[path = "common/capped.rs"]
mod capped;
#[path = "common/ratchet.rs"]
mod ratchet;
#[path = "common/scratch.rs"]
mod scratch;

use arch_scan::{compare, Counts};
use scratch::Scratch;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

const CEILINGS: &str = "docs/unknown-receivers.toml";
const SECTION: &str = "unknown_receivers";

/// The directories whose programs are built, one row each: every `.wj` file with a `fn main` that is in no package.
const CORPORA: &[&str] = &[
    "bench/agent-dx/solutions",
    "bench/interp",
    "examples",
    "tests/codegen_correctness_corpus",
    "tests/conformance",
    "tests/conformance_programs",
    "tests/drift_corpus",
    "tests/effects",
    "tests/engine_parity",
    "tests/f32_parity",
    "tests/golden",
    "tests/interpreter_corpus",
    "tests/project_corpus",
    "tests/spec",
];

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// The single-file programs under `dir`, sorted.
fn programs(dir: &Path) -> Vec<PathBuf> {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("read {}: {e}", dir.display()))
        .flatten()
        .map(|e| e.path())
        .collect();
    entries.sort();
    if entries.iter().any(|p| p.ends_with("wj.toml")) {
        return Vec::new();
    }
    let mut out = Vec::new();
    for p in entries {
        if p.is_dir() {
            out.extend(programs(&p));
        } else if p.extension().is_some_and(|e| e == "wj")
            && std::fs::read_to_string(&p).is_ok_and(|s| s.contains("fn main"))
        {
            out.push(p);
        }
    }
    out
}

/// The calls of one program that the build reports, as `<file>:<line>:<column> <method>`; none when the build refuses it.
fn unknown_calls(program: &Path, scratch: &Path) -> BTreeSet<String> {
    let report = scratch.join("calls.txt");
    let _ = std::fs::remove_file(&report);
    let built = capped::capped(&mut Command::new(env!("CARGO_BIN_EXE_wj")))
        .args(["build", "--no-cargo", "--no-lint", "-q", "-o"])
        .arg(scratch.join("out"))
        .arg(program)
        .current_dir(scratch)
        .env("WJ_UNKNOWN_RECEIVERS", &report)
        .env("WJ_NO_STALE_WARN", "1")
        .output()
        .expect("run wj");
    if !built.status.success() {
        return BTreeSet::new();
    }
    let prefix = format!("{}/", root().display());
    std::fs::read_to_string(&report)
        .unwrap_or_default()
        .lines()
        .map(|l| l.replacen(&prefix, "", 1).replace('\t', " "))
        .collect()
}

/// The reported calls of every corpus. A module that two programs share is counted once.
fn measure() -> Vec<(&'static str, BTreeSet<String>)> {
    let jobs: Vec<(usize, PathBuf)> = CORPORA
        .iter()
        .enumerate()
        .flat_map(|(i, dir)| programs(&root().join(dir)).into_iter().map(move |p| (i, p)))
        .collect();
    let found = Mutex::new(vec![BTreeSet::new(); CORPORA.len()]);
    let next = AtomicUsize::new(0);
    let workers = std::thread::available_parallelism().map_or(1, |n| n.get());
    std::thread::scope(|s| {
        for _ in 0..workers {
            s.spawn(|| {
                let scratch = Scratch::new("unknown-receivers");
                while let Some((corpus, program)) = jobs.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let calls = unknown_calls(program, scratch.path());
                    found.lock().unwrap()[*corpus].extend(calls);
                }
            });
        }
    });
    CORPORA
        .iter()
        .copied()
        .zip(found.into_inner().unwrap())
        .collect()
}

fn counts(measured: &[(&'static str, BTreeSet<String>)]) -> Counts {
    measured
        .iter()
        .map(|(dir, calls)| (dir.to_string(), calls.len() as u64))
        .collect()
}

fn ceilings() -> Counts {
    let text = std::fs::read_to_string(root().join(CEILINGS)).unwrap_or_default();
    ratchet::parse_rows(&text, ratchet::Format::Toml)
        .into_values()
        .map(|row| (row.key, row.value))
        .collect()
}

#[test]
fn unknown_receivers_do_not_grow() {
    let measured = measure();
    let diff = compare(&counts(&measured), &ceilings());
    ratchet::note_can_tighten(SECTION, &diff.stale);
    let grown: Vec<String> = diff
        .regressions
        .iter()
        .map(|(dir, now, ceiling)| {
            let calls = measured
                .iter()
                .find(|(d, _)| d == dir)
                .map(|(_, c)| c.iter().cloned().collect::<Vec<_>>());
            format!(
                "{dir}: {now} calls, the ceiling is {ceiling}\n    {}",
                calls.unwrap_or_default().join("\n    ")
            )
        })
        .collect();
    assert!(
        grown.is_empty(),
        "more method calls on a receiver whose type the compiler does not know. Make the compiler type the receiver, or \
         raise the row of {CEILINGS} on purpose for a new program (`# ratchet-raise <value>: <reason>`):\n{}",
        grown.join("\n")
    );
}

/// The report the gate counts: a call on a value of unknown type is a line, a call on a typed one is not.
#[test]
fn the_build_reports_the_calls_it_cannot_type() {
    let scratch = Scratch::new("unknown-receiver-report");
    let program = scratch.path().join("main.wj");
    let src = "fn main() {\n    let mut words = [\"b\", \"a\"]\n    words.sort_by(|a, b| a.cmp(b))\n    println(\"${words.len()}\")\n}\n";
    std::fs::write(&program, src).unwrap();
    let calls: Vec<String> = unknown_calls(&program, scratch.path())
        .into_iter()
        .collect();
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert!(
        calls[0].ends_with("main.wj:3:27 cmp"),
        "`a` of the closure is the one receiver without a type: {calls:?}"
    );
}

#[test]
#[ignore = "writes docs/unknown-receivers.toml"]
fn regenerate() {
    let path = root().join(CEILINGS);
    let (now, old) = (counts(&measure()), ceilings());
    let raised = compare(&now, &old).regressions;
    assert!(
        old.is_empty() || raised.is_empty(),
        "refusing to raise a ceiling: {raised:?}"
    );
    let mut s = format!(
        "# Method calls on a receiver whose type the Rust backend does not know, per directory of programs\n\
         # (tests/unknown_receiver_ratchet_test.rs). CEILINGS: measured <= ceiling; lowered only by\n\
         # scripts/ratchet-tighten.sh; one row per key, blank line between rows.\n\
         # Total: {}\n\n[{SECTION}]\n",
        now.values().sum::<u64>()
    );
    for (dir, n) in &now {
        if old.is_empty() && *n > 0 {
            s.push_str(&format!(
                "\n# ratchet-raise {n}: first count\n\"{dir}\" = {n}\n"
            ));
        } else {
            s.push_str(&format!("\n\"{dir}\" = {n}\n"));
        }
    }
    std::fs::write(path, s).unwrap();
}
