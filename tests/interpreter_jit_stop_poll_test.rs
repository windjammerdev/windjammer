#![cfg(any(
    not(any(
        feature = "parser_tests",
        feature = "analyzer_tests",
        feature = "codegen_tests",
        feature = "interpreter_tests",
        feature = "conformance_tests",
        feature = "integration_tests",
    )),
    feature = "interpreter_tests",
))]

//! Every loop in machine code sees the cooperative stop (`wj test --interpret --timeout`), whatever encloses it and
//! whatever its body does. The poll of a loop head is a load of a flag that another thread sets
//! (`src/interpreter/resolved/jit/mod.rs::stop_is_set`); as an ordinary load it was merged with the poll of the enclosing
//! loop, or with the poll at a function's entry, when nothing in the inner loop stores, calls or traps, and that loop
//! ran until the watchdog ended the process.
//!
//! The corpus: every pair of an outer and an inner loop form with every kind of body, three loops deep with short inner
//! ranges, a function unit, a function of integers, an inlined step call, and a loop around a blocking std call. In
//! each, short loops run first until machine code has taken over, and then one never ends. The oracle is the test
//! runner's own ending: the summary line is printed only when the run unwinds (the watchdog's exit fallback prints
//! none). Mutant `stopreuse` (debug builds) is the ordinary load.

#[path = "common/mutant.rs"]
mod mutant;

use mutant::Arm;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use tempfile::TempDir;

const WJ: &str = env!("CARGO_BIN_EXE_wj");

struct Spin {
    name: String,
    text: String,
    /// `WJ_JIT_INLINE_STEP`.
    step: bool,
    /// Mutant `stopreuse` takes its stop away (nothing in the loop that never ends stores, calls or traps).
    killed: bool,
}

/// What the body of the inner loop does with its counter `k`: a name, the statement, and whether the optimizer may
/// carry a loaded value over it.
const BODIES: [(&str, &str, bool); 5] = [
    ("nothing", "", true),
    ("count", "s = s + 1", true),
    ("float", "t = t + 0.5", true),
    ("modulo", "s = (s + k) % 1000", false),
    ("store", "xs[0] = k", false),
];

/// An inner loop of `lim` iterations inside a loop that never ends; `lim` is 3 until the outer loop is hot.
fn nested(outer_for: bool, inner_for: bool, body: &str) -> String {
    let inner = match inner_for {
        true => format!("        for k in 0..lim {{\n            {body}\n        }}\n"),
        false => format!("        let mut k = 0\n        while k < lim {{\n            {body}\n            k = k + 1\n        }}\n"),
    };
    let work = format!("        let mut lim = 3\n        if n > 100000 {{\n            lim = 4000000000000\n        }}\n{inner}");
    let outer = match outer_for {
        true => format!("    for n in 0..4000000000000 {{\n{work}    }}\n"),
        false => {
            format!("    let mut n = 0\n    while n >= 0 {{\n{work}        n = n + 1\n    }}\n")
        }
    };
    format!(
        "@test\nfn test_spins_forever() {{\n    let mut s = 0\n    let mut t = 0.0\n    let mut xs: Vec<int> = Vec::new()\n    xs.push(0)\n{outer}    assert_eq(s, -1)\n    assert(t < xs.len() as f64)\n}}\n"
    )
}

const THREE_DEEP: &str = "@test
fn test_spins_forever() {
    let mut s = 0
    for a in 0..4000000000000 {
        for b in 0..1000 {
            for c in 0..1000 {
                s = (s * 31 + b + c) % 1000003
            }
        }
    }
    assert_eq(s, -1)
}
";

const FUNCTION_UNIT: &str = "fn spin(lim: int) {
    let mut k = 0
    while k < lim {
        let mut j = 0
        while j < lim {
            j = j + 1
        }
        k = k + 1
    }
}

@test
fn test_spins_forever() {
    for n in 0..1000 {
        spin(3)
    }
    spin(4000000000000)
}
";

const INT_FUNCTION: &str = "fn spin(lim: i64, step: i64) -> i64 {
    let mut k: i64 = 0
    while k != lim {
        k = k + step
    }
    k
}

@test
fn test_spins_forever() {
    let mut s = 0
    for n in 0..1000 {
        s = s + spin(3, 1)
    }
    assert_eq(spin(1, 0), s)
}
";

/// The step call changes state before it spins: its exit must be the stop, not the failed resume of an inlined call.
const INLINED_STEP: &str = "struct Body {
    x: f64,
    y: f64,
}

fn step(bs: Vec<Body>, lim: int, dt: f64) {
    let mut k = 0
    while k < lim {
        bs[0].x += dt
        bs[1].y += dt * bs[0].x
        k += 1
    }
}

@test
fn test_spins_forever() {
    let mut bs: Vec<Body> = Vec::new()
    bs.push(Body { x: 1.0, y: 2.0 })
    bs.push(Body { x: 1.0, y: 2.0 })
    let mut n = 0
    while n >= 0 {
        let mut lim = 2
        if n > 100000 {
            lim = 4000000000000
        }
        step(bs, lim, 0.5)
        n = n + 1
    }
}
";

/// Each iteration blocks for 50 ms once the loop is hot (the call is a statement machine code hands to the closures).
const BLOCKING_CALL: &str = "use std::time

@test
fn test_spins_forever() {
    let mut s = 0
    let mut n = 0
    while n >= 0 {
        s = (s * 31 + n) % 1000003
        s = s + 1
        n = n + 1
        if n > 100000 {
            time::sleep_millis(50)
        }
    }
    assert_eq(s, -1)
}
";

fn corpus() -> Vec<Spin> {
    let mut all = Vec::new();
    for outer_for in [false, true] {
        for inner_for in [false, true] {
            for (what, body, pure) in BODIES {
                let form = |f: bool| if f { "for" } else { "while" };
                all.push(Spin {
                    name: format!("{} in {}, body: {what}", form(inner_for), form(outer_for)),
                    text: nested(outer_for, inner_for, body),
                    step: false,
                    killed: pure,
                });
            }
        }
    }
    for (name, text, step, killed) in [
        ("three deep", THREE_DEEP, false, false),
        ("function unit", FUNCTION_UNIT, false, true),
        ("int function", INT_FUNCTION, false, true),
        ("inlined step", INLINED_STEP, true, false),
        ("blocking call", BLOCKING_CALL, false, false),
    ] {
        all.push(Spin {
            name: name.into(),
            text: text.into(),
            step,
            killed,
        });
    }
    all
}

#[derive(Debug)]
struct Run {
    code: Option<i32>,
    out: String,
    err: String,
}

impl Run {
    /// The run unwound: its summary line counts the test as timed out.
    fn stopped(&self) -> bool {
        self.code == Some(124)
            && self.out.contains("test result: FAILED")
            && self.out.contains("1 timed out")
    }
}

fn run(p: &Spin, arm: Arm) -> Run {
    let dir = TempDir::new().unwrap();
    std::fs::create_dir(dir.path().join("t")).unwrap();
    std::fs::write(dir.path().join("t/spin_test.wj"), &p.text).unwrap();
    let mut c = Command::new(WJ);
    for v in [
        "WJ_JIT",
        "WJ_JIT_LOOP_HOT",
        "WJ_JIT_DEBUG",
        "WJ_JIT_INLINE_STEP",
        "WJ_AGENT",
        "WJ_TEST_ENGINE",
    ] {
        c.env_remove(v);
    }
    arm.apply(&mut c);
    if p.step {
        c.env("WJ_JIT_INLINE_STEP", "1");
    }
    let o = c
        .args(["test", "--interpret", "--timeout", "1", "t"])
        .current_dir(dir.path())
        .output()
        .unwrap();
    Run {
        code: o.status.code(),
        out: String::from_utf8_lossy(&o.stdout).into(),
        err: String::from_utf8_lossy(&o.stderr).into(),
    }
}

/// `f` over `items` on a few threads (each run spins for its whole time limit); the failures' texts.
fn failures(items: &[Spin], f: impl Fn(&Spin) -> Result<(), String> + Sync) -> Vec<String> {
    let next = AtomicUsize::new(0);
    let threads = std::thread::available_parallelism()
        .map_or(2, |n| n.get())
        .clamp(1, 4);
    std::thread::scope(|s| {
        let work = || {
            let mut bad = Vec::new();
            while let Some(p) = items.get(next.fetch_add(1, Ordering::Relaxed)) {
                bad.extend(f(p).err());
            }
            bad
        };
        let handles: Vec<_> = (0..threads).map(|_| s.spawn(work)).collect();
        handles
            .into_iter()
            .flat_map(|h| h.join().unwrap())
            .collect()
    })
}

#[test]
fn every_loop_in_machine_code_sees_the_stop() {
    let bad = failures(&corpus(), |p| {
        let r = run(p, Arm::NONE);
        match r.stopped() {
            true => Ok(()),
            false => Err(format!(
                "{}: not stopped cooperatively (exit {:?})\n{}\n{}\n{}",
                p.name, r.code, r.out, r.err, p.text
            )),
        }
    });
    assert!(
        bad.is_empty(),
        "{} programs missed the stop:\n{}",
        bad.len(),
        bad.join("\n---\n")
    );
}

/// The sweep can fail: with the flag read by an ordinary load, each program whose endless loop stores, calls and traps
/// nothing runs into the watchdog's exit fallback, and the others still stop.
#[cfg(debug_assertions)]
#[test]
fn an_ordinary_load_of_the_flag_misses_the_stop() {
    let bad = failures(&corpus(), |p| {
        let runner = |a: Arm| run(p, a);
        let stops: mutant::Reach<Run> = ("the run is stopped cooperatively", &Run::stopped);
        match p.killed {
            true => mutant::killed(&p.name, "stopreuse", &runner, stops, &|_, m| !m.stopped())
                .map(|_| ()),
            false => mutant::spared(&p.name, "stopreuse", &runner, stops, &|_, m| m.stopped())
                .map(|_| ()),
        }
    });
    assert!(bad.is_empty(), "{}", bad.join("\n---\n"));
}
