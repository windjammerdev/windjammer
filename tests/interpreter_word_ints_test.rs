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

//! `u64` and `usize` are typed integers in the resolved engine (docs/design/interp-soundness/word-ints.md): loops over
//! lengths and indices take the typed paths, every result, panic and backtrace stays the tree walker's, and each rule
//! that keeps a number outside its width off the typed paths is needed.

#[path = "common/mutant.rs"]
mod mutant;
#[path = "common/scratch.rs"]
mod scratch;

use mutant::Arm;
use scratch::Scratch;
use std::path::Path;
use std::process::Command;

const WJ: &str = env!("CARGO_BIN_EXE_wj");

/// What one run shows: stdout, stderr without the `WJ_JIT_DEBUG` report lines, the exit status, and the `[fast]` counts.
#[derive(Debug, Clone)]
struct Run {
    out: String,
    err: String,
    code: Option<i32>,
    counts: Vec<(String, u64)>,
}

impl Run {
    fn shown(&self) -> (&str, &str, Option<i32>) {
        (&self.out, &self.err, self.code)
    }
    fn count(&self, path: &str) -> u64 {
        self.counts
            .iter()
            .find(|(n, _)| n == path)
            .map_or(0, |(_, c)| *c)
    }
}

fn run(file: &Path, engine: &str, loop_hot: Option<&str>, arm: Arm) -> Run {
    let mut c = Command::new(WJ);
    c.args(["run", "--interpret", "--no-lint", "--engine", engine])
        .arg(file)
        .stdin(std::process::Stdio::null());
    arm.apply(
        c.env_remove("WJ_JIT")
            .env_remove("WJ_JIT_LOOP_HOT")
            .env("WJ_JIT_DEBUG", "1"),
    );
    if let Some(h) = loop_hot {
        c.env("WJ_JIT_LOOP_HOT", h);
    }
    let o = c.output().unwrap();
    let all = String::from_utf8_lossy(&o.stderr).into_owned();
    let report = |l: &&str| {
        ["[fast]", "[fallback]", "[jit]", "[gpu]"]
            .iter()
            .any(|p| l.starts_with(p))
    };
    let fast = all
        .lines()
        .find_map(|l| l.strip_prefix("[fast] "))
        .unwrap_or_default();
    let words: Vec<&str> = fast.split_whitespace().collect();
    Run {
        out: String::from_utf8_lossy(&o.stdout).into_owned(),
        err: all
            .lines()
            .filter(|l| !report(l))
            .collect::<Vec<_>>()
            .join("\n"),
        code: o.status.code(),
        counts: words
            .chunks(2)
            .filter_map(|w| Some((w.first()?.to_string(), w.get(1)?.parse().ok()?)))
            .collect(),
    }
}

/// Runs `source` in the walker and in the resolved engine (its loops in the closures, then entered as machine code at once):
/// the same output, error text and status. Returns the closure run.
fn same_as_walker(dir: &Scratch, name: &str, source: &str) -> Run {
    let file = dir.path().join(format!("{name}.wj"));
    std::fs::write(&file, source).unwrap();
    let walker = run(&file, "walker", None, Arm::NONE);
    let closures = run(&file, "resolved", Some("4000000000"), Arm::NONE);
    for (how, r) in [
        ("closures", &closures),
        (
            "eager machine code",
            &run(&file, "resolved", Some("0"), Arm::NONE),
        ),
    ] {
        assert_eq!(
            r.shown(),
            walker.shown(),
            "{name} ({how}) differs from the walker:\n{source}"
        );
    }
    closures
}

/// A counter written `let mut i = 0`, used as an index and compared with a length: its slot, the length and every element
/// read are on the typed paths.
#[test]
fn an_untyped_counter_used_as_an_index_runs_on_the_typed_paths() {
    let dir = Scratch::new("word-ints-counter");
    let r = same_as_walker(
        &dir,
        "counter",
        "fn sum(v: Vec<int>) -> int {\n    let n = v.len()\n    let mut s = 0\n    let mut i = 0\n    while i < n {\n        s += v[i]\n        i += 1\n    }\n    s\n}\n\n\
         fn main() {\n    let v: Vec<int> = [3, 1, 4, 1, 5, 9, 2, 6, 5, 3]\n    println(\"${sum(v)}\")\n}\n",
    );
    assert_eq!(r.out, "39\n");
    assert!(
        r.count("wordslot") >= 2,
        "`n` and `i` are typed slots: {:?}",
        r.counts
    );
    assert_eq!(
        (r.count("lentyped"), r.count("elemread")),
        (1, 10),
        "{:?}",
        r.counts
    );
}

/// Subtracting below zero panics as the compiled program does, where the subtraction is.
#[test]
fn a_usize_below_zero_panics() {
    let dir = Scratch::new("word-ints-below");
    let r = same_as_walker(&dir, "below", "fn dec(n: usize) -> usize {\n    n - 1\n}\n\nfn main() {\n    println(\"${dec(1)}\")\n    println(\"${dec(0)}\")\n}\n");
    assert_eq!((r.out.as_str(), r.code), ("0\n", Some(101)));
    assert!(
        r.err.contains("below.wj:2:7") && r.err.contains("attempt to subtract with overflow"),
        "{}",
        r.err
    );
    assert!(
        r.count("wordcall") >= 2,
        "both calls are typed: {:?}",
        r.counts
    );
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn pick<'a>(&mut self, xs: &[&'a str]) -> &'a str {
        xs[(self.next() % xs.len() as u64) as usize]
    }
}

/// An expression over variables of one unsigned width. Most values stay small; some literals sit at the ends of the
/// width, so additions, subtractions and products overflow, and some divisors and shift counts are variables.
fn expr(r: &mut Rng, vars: &[&str], depth: u32) -> String {
    if depth == 0 || r.next().is_multiple_of(4) {
        return match r.next() % 12 {
            0 => r
                .pick(&[
                    "18446744073709551615",
                    "9223372036854775808",
                    "9223372036854775807",
                ])
                .to_string(),
            1..=4 => (r.next() % 9).to_string(),
            _ => r.pick(vars).to_string(),
        };
    }
    let op = r.pick(&["+", "+", "+", "-", "*", "/", "%", "&", "|", "^", ">>", "<<"]);
    let rhs = match op {
        "/" | "%" if !r.next().is_multiple_of(8) => (1 + r.next() % 97).to_string(),
        "<<" | ">>" => r.pick(&["1", "3", "63", "(a % 66)"]).to_string(),
        _ => expr(r, vars, depth - 1),
    };
    format!("({} {op} {rhs})", expr(r, vars, depth - 1))
}

fn condition(r: &mut Rng, vars: &[&str]) -> String {
    let op = r.pick(&["<", "<=", ">", ">=", "==", "!="]);
    format!("{} {op} {}", expr(r, vars, 1), expr(r, vars, 1))
}

/// A program over `u64` or `usize`: a helper with an early return, a recursive one, a loop indexing a vector by a
/// computed index (sometimes out of bounds) and casts to every width.
fn program(seed: u64) -> String {
    let mut r = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
    let t = r.pick(&["u64", "usize"]);
    let vars = ["a", "b", "x"];
    let (start, end) = (r.next() % 3, 6 + r.next() % 12);
    let len = 8 + r.next() % 8;
    let to = r.pick(&["u8", "i8", "u16", "i32", "u32", "i64", "usize", "u64"]);
    let elems: Vec<String> = (0..len).map(|k| (k * 7 % 11).to_string()).collect();
    format!(
        "fn f(a: {t}, b: {t}) -> {t} {{\n    let x: {t} = {}\n    if {} {{\n        return x\n    }}\n    {}\n}}\n\n\
         fn down(a: {t}, b: {t}) -> {t} {{\n    if a == 0 {{\n        return b\n    }}\n    down(a - 1, {})\n}}\n\n\
         fn main() {{\n    let v: Vec<{t}> = [{}]\n    let n = v.len()\n    let mut total: {t} = 1\n    let mut i = {start}\n    while i < {end} {{\n        \
         let a = i as {t}\n        let b = v[(i * {}) % n]\n        let x = f(a, b)\n        println(\"${{i}} ${{x}} ${{x as {to}}} ${{down(a % 5, b)}}\")\n        \
         total = total ^ x\n        if {} {{\n            total = total / 3\n        }}\n        i += 1\n    }}\n    println(\"${{total}} ${{v[n - 1]}} ${{v[{end} - 5]}}\")\n}}\n",
        expr(&mut r, &["a", "b"], 2),
        condition(&mut r, &vars),
        expr(&mut r, &vars, 2),
        expr(&mut r, &["a", "b"], 1),
        elems.join(", "),
        1 + r.next() % 5,
        condition(&mut r, &vars),
    )
}

#[test]
fn generated_unsigned_programs_match_the_walker() {
    let dir = Scratch::new("word-ints-generated");
    let (mut panicked, mut finished, mut refused) = (0, 0, Vec::new());
    for seed in 0..80 {
        let source = program(seed);
        let r = same_as_walker(&dir, &format!("g{seed}"), &source);
        assert!(
            r.count("wordslot") > 0,
            "seed {seed} has no typed unsigned local: {:?}\n{source}\n{}",
            r.counts,
            r.err
        );
        match r.code {
            Some(0) => finished += 1,
            Some(101) => panicked += 1,
            _ => refused.push((seed, r.err)),
        }
    }
    assert!(refused.is_empty(), "programs that did not run: {refused:?}");
    assert!(
        finished >= 15 && panicked >= 15,
        "both ends are covered: {finished} finished, {panicked} panicked"
    );
}

/// A number bound to a `usize` from another width keeps its value in the walker; compiled code refuses the binding, so
/// this program is not in a corpus of programs that build.
const BOUND: &str = "fn main() {\n    let x: i64 = 0 - 1\n    let z: usize = x\n    let n: usize = 2\n    println(\"${z} ${z + 3} ${z < n}\")\n}\n";

#[test]
fn a_number_bound_outside_its_width_keeps_its_value() {
    let dir = Scratch::new("word-ints-bound");
    let r = same_as_walker(&dir, "bound", BOUND);
    assert_eq!((r.out.as_str(), r.code), ("-1 2 true\n", Some(0)));
    assert!(r.count("wordslot") > 0, "`n` is typed: {:?}", r.counts);
}

/// Each rule that keeps a number outside its width off the typed paths, broken: the program of such numbers no longer
/// shows what the walker shows.
#[test]
#[cfg(debug_assertions)]
fn every_word_rule_is_load_bearing() {
    let mixed = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/engine_parity/word_int_mixed.wj");
    let dir = Scratch::new("word-ints-rules");
    let bound = dir.path().join("bound.wj");
    std::fs::write(&bound, BOUND).unwrap();
    for (file, m) in [
        (&mixed, "wordcallany"),
        (&mixed, "wordretany"),
        (&bound, "wordletany"),
    ] {
        let walker = run(file, "walker", None, Arm::NONE);
        let reach =
            |r: &Run| r.shown() == walker.shown() && r.code == Some(0) && r.count("wordslot") > 0;
        mutant::killed(
            &file.display().to_string(),
            m,
            &|a| run(file, "resolved", None, a),
            ("the walker's output, with typed slots", &reach),
            &|_, r| r.shown() != walker.shown(),
        )
        .unwrap_or_else(|e| panic!("{e}"));
    }
}
