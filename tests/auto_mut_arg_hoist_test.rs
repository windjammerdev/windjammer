#![cfg(any(
    not(any(
        feature = "parser_tests",
        feature = "analyzer_tests",
        feature = "codegen_tests",
        feature = "interpreter_tests",
        feature = "conformance_tests",
        feature = "integration_tests",
    )),
    feature = "codegen_tests",
))]

//! A call that borrows a place mutably (an inferred `&mut` parameter, or a `&mut self` receiver) while a later
//! argument uses the same place: `rand_point(rng, 6, rng.below(4) as f32 * 100.0, 30.0)` was emitted as
//! `rand_point(&mut rng, 6_usize, rng.below(4_u64) as f32 * 100.0_f32, 30.0_f32)`, which rustc refuses (E0499).
//! The later arguments are evaluated into temps first, in source order. The oracle is the interpreter: the built
//! program prints what `wj run --interpret` prints (left-to-right evaluation). Calls on disjoint places, and a
//! `&mut self` call whose argument only reads the receiver (Rust's two-phase borrow), are emitted unchanged.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};
use tempfile::TempDir;

const WJ: &str = env!("CARGO_BIN_EXE_wj");

const RNG: &str = r#"
struct Rng {
    state: u64,
}

impl Rng {
    fn below(self, n: u64) -> u64 {
        self.state = (self.state * 1103515245 + 12345) % 2147483648
        self.state % n
    }

    fn skip(self, extra: u64) -> u64 {
        self.state = self.state + extra
        self.state
    }
}
"#;

fn text(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

/// Transpile `src`, build the Rust with rustc, run it; returns (generated Rust, program stdout).
fn build_and_run(dir: &Path, src: &str) -> (String, String) {
    let file = dir.join("p.wj");
    fs::write(&file, src).unwrap();
    let out = Command::new(WJ)
        .args(["build", "--no-cargo", "-o"])
        .arg(dir.join("out"))
        .arg(&file)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(out.status.success(), "wj build failed:\n{}", text(&out));
    let rs = dir.join("out").join("p.rs");
    let code = fs::read_to_string(&rs).unwrap();
    let bin = dir.join("p_bin");
    let rustc = Command::new("rustc")
        .args(["--edition=2021", "-o"])
        .arg(&bin)
        .arg(&rs)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        rustc.status.success(),
        "generated Rust must compile (E0499 on a place borrowed by an earlier argument)\n{code}\n{}",
        text(&rustc)
    );
    let run = Command::new(&bin).current_dir(dir).output().unwrap();
    assert!(
        run.status.success(),
        "built program failed:\n{}",
        text(&run)
    );
    (code, String::from_utf8_lossy(&run.stdout).to_string())
}

fn interpret(dir: &Path, src: &str) -> String {
    let file = dir.join("i.wj");
    fs::write(&file, src).unwrap();
    let out = Command::new(WJ)
        .args(["run", "--interpret"])
        .arg(&file)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(out.status.success(), "interpreter failed:\n{}", text(&out));
    String::from_utf8_lossy(&out.stdout).to_string()
}

#[test]
fn later_argument_on_a_mut_borrowed_place_is_evaluated_first() {
    let src = format!(
        r#"{RNG}
struct Point {{
    x: f32,
    y: f32,
}}

fn rand_point(rng: Rng, k: usize, base: f32, spread: f32) -> Point {{
    let r = rng.below(k as u64) as f32
    Point {{ x: base + r, y: spread }}
}}

fn pick(seen: u64, rng: Rng, drawn: u64) -> u64 {{
    rng.below(2)
    seen * 100 + drawn
}}

fn main() {{
    let mut rng = Rng {{ state: 7 }}
    // free function: inferred `&mut` parameter, a later argument calls a `&mut self` method on the same place
    let p = rand_point(rng, 6, (rng.below(4) as f32) * 100.0, 30.0)
    println("${{p.x}} ${{p.y}} ${{rng.state}}")
    // method: inferred `&mut self` receiver, the argument changes the receiver
    let s = rng.skip(rng.below(10))
    println("${{s}} ${{rng.state}}")
    // order: the first argument reads the place before the third changes it
    let q = pick(rng.state % 1000, rng, rng.below(10))
    println("${{q}} ${{rng.state}}")
}}
"#
    );
    let dir = TempDir::new().unwrap();
    let expected = "3 30 642666333\n712265946 712265946\n94609 338191336\n";
    assert_eq!(
        interpret(dir.path(), &src),
        expected,
        "interpreter oracle (left-to-right evaluation)"
    );
    let (code, stdout) = build_and_run(dir.path(), &src);
    assert_eq!(
        stdout, expected,
        "compiled program must evaluate arguments left to right\n{code}"
    );
}

#[test]
fn disjoint_places_and_two_phase_reads_are_not_hoisted() {
    let src = format!(
        r#"{RNG}
struct Pair {{
    a: Rng,
    b: Rng,
}}

fn scale(rng: Rng, by: u64) -> u64 {{
    rng.state = rng.state * by
    rng.state
}}

fn main() {{
    let mut rng = Rng {{ state: 7 }}
    let mut other = Rng {{ state: 3 }}
    let t = scale(rng, other.below(5))
    let s = rng.skip(rng.state)
    let mut pair = Pair {{ a: Rng {{ state: 1 }}, b: Rng {{ state: 2 }} }}
    let u = scale(pair.a, pair.b.below(4))
    println("${{t}} ${{s}} ${{u}} ${{other.state}} ${{pair.a.state}} ${{pair.b.state}}")
}}
"#
    );
    let dir = TempDir::new().unwrap();
    let expected = "14 28 3 1163074432 3 59559187\n";
    assert_eq!(interpret(dir.path(), &src), expected);
    let (code, stdout) = build_and_run(dir.path(), &src);
    assert_eq!(stdout, expected, "{code}");
    assert!(
        !code.contains("__wj_arg"),
        "no temps when the later argument uses a different place or only reads a two-phase receiver:\n{code}"
    );
}
