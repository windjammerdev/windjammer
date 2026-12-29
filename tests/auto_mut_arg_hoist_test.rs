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

/// The built program prints what the interpreter prints; returns the generated Rust.
fn compiled_matches_interpreter(src: &str, expected: &str) -> String {
    let dir = TempDir::new().unwrap();
    assert_eq!(
        interpret(dir.path(), src),
        expected,
        "interpreter oracle (left-to-right evaluation)"
    );
    let (code, stdout) = build_and_run(dir.path(), src);
    assert_eq!(
        stdout, expected,
        "compiled program must evaluate the receiver and arguments left to right\n{code}"
    );
    code
}

const COUNTER: &str = r#"
struct Counter {
    n: int,
}

impl Counter {
    fn next(self) -> int {
        self.n = self.n + 1
        self.n - 1
    }
}
"#;

#[test]
fn index_operand_of_a_borrowed_argument_runs_before_later_arguments() {
    // `v[c.next()]` picks slot 0 before the second argument reads `c.n` (1) and `v.len()`.
    let src = format!(
        r#"{COUNTER}
fn add_to(slot: int, x: int) {{
    slot = slot + x
}}

fn main() {{
    let mut c = Counter {{ n: 0 }}
    let mut v = [10, 20, 30]
    add_to(v[c.next()], v.len() as int * 100 + c.n)
    println("${{v[0]}} ${{v[1]}} ${{v[2]}} ${{c.n}}")
}}
"#
    );
    let code = compiled_matches_interpreter(&src, "311 20 30 1\n");
    assert!(code.contains("__wj_idx0_0"), "{code}");
}

#[test]
fn index_operand_of_a_mut_receiver_runs_before_the_arguments() {
    // `bags[c.next()]` picks bag 0 before the argument takes from bag 1 and reads `c.n`.
    let src = format!(
        r#"{COUNTER}
struct Bag {{
    items: Vec<int>,
}}

impl Bag {{
    fn put(self, x: int) {{
        self.items.push(x)
    }}

    fn take(self) -> int {{
        self.items.pop().unwrap_or(0)
    }}
}}

fn main() {{
    let mut c = Counter {{ n: 0 }}
    let mut bags = [Bag {{ items: [] }}, Bag {{ items: [7] }}]
    bags[c.next()].put(bags[1].take() * 10 + c.n)
    println("${{bags[0].items[0]}} ${{bags[1].items.len()}} ${{c.n}}")
}}
"#
    );
    let code = compiled_matches_interpreter(&src, "71 0 1\n");
    assert!(code.contains("__wj_recv_idx0"), "{code}");
}

#[test]
fn shared_argument_changed_by_a_later_argument_is_passed_as_its_copy() {
    // `list` is passed (by value in the interpreter) before `grow(list)` pushes onto it: `pick` sees 2 items.
    let src = format!(
        r#"{RNG}
fn grow(list: Vec<int>) -> int {{
    list.push(9)
    0
}}

fn pick(list: Vec<int>, rng: Rng, k: u64) -> int {{
    rng.below(2)
    list.len() as int * 100 + k as int
}}

fn main() {{
    let mut rng = Rng {{ state: 7 }}
    let mut list = [1, 2]
    let r = pick(list, rng, grow(list) as u64 + rng.below(5))
    println("${{r}} ${{list.len()}}")
}}
"#
    );
    let code = compiled_matches_interpreter(&src, "201 3\n");
    assert!(code.contains(".clone()"), "{code}");
}

#[test]
fn receiver_through_an_index_conflicts_with_any_later_use() {
    // `IndexMut` takes no two-phase borrow: `v[i].push(v.len())` needs the length first.
    let src = r#"
fn main() {
    let mut v = [[1], [2, 3]]
    let mut i = 1
    v[i].push(v.len() as int)
    i = 0
    v[i].push(v[1].len() as int)
    println("${v[0].len()} ${v[1][2]} ${v[0][1]}")
}
"#;
    compiled_matches_interpreter(src, "2 2 3\n");
}

/// The interpreter prints `expected`; the generated Rust is either refused by rustc with the borrow conflict
/// (nothing hoisted) or prints `expected` too. It never compiles to a different answer.
fn compiled_never_differs(src: &str, expected: &str) {
    let dir = TempDir::new().unwrap();
    assert_eq!(interpret(dir.path(), src), expected, "interpreter oracle");
    let file = dir.path().join("p.wj");
    fs::write(&file, src).unwrap();
    let out = Command::new(WJ)
        .args(["build", "--no-cargo", "-o"])
        .arg(dir.path().join("out"))
        .arg(&file)
        .output()
        .unwrap();
    assert!(out.status.success(), "wj build failed:\n{}", text(&out));
    let rs = dir.path().join("out").join("p.rs");
    let code = fs::read_to_string(&rs).unwrap();
    let bin = dir.path().join("p_bin");
    let rustc = Command::new("rustc")
        .args(["--edition=2021", "-o"])
        .arg(&bin)
        .arg(&rs)
        .output()
        .unwrap();
    if !rustc.status.success() {
        let err = text(&rustc);
        assert!(
            err.contains("E0499") || err.contains("E0502"),
            "a refused call must keep its borrow error\n{code}\n{err}"
        );
        return;
    }
    let run = Command::new(&bin).output().unwrap();
    assert_eq!(
        String::from_utf8_lossy(&run.stdout),
        expected,
        "compiled program must not read a place after a hoisted argument changed it\n{code}"
    );
}

const GROW: &str = r#"
fn grow(list: Vec<int>) -> u64 {
    list.push(9)
    0
}
"#;

#[test]
fn shared_argument_whose_element_a_later_argument_changes_is_passed_as_its_copy() {
    // `grow(lists[0])` changes `lists` through an element. Killed by accepting only binding and field paths as
    // a passed place (an `Index` argument is then not a change, and `pick` sees 3 items: `301 3`).
    let src = format!(
        r#"{RNG}{GROW}
fn pick(lists: Vec<Vec<int>>, rng: Rng, k: u64) -> int {{
    rng.below(2)
    lists[0].len() as int * 100 + k as int
}}

fn main() {{
    let mut rng = Rng {{ state: 7 }}
    let mut lists = [[1, 2], [3]]
    let r = pick(lists, rng, grow(lists[0]) + rng.below(5))
    println("${{r}} ${{lists[0].len()}}")
}}
"#
    );
    let code = compiled_matches_interpreter(&src, "201 3\n");
    assert!(code.contains(".clone()"), "{code}");
}

#[test]
fn receiver_whose_element_a_later_argument_changes_is_not_read_late() {
    // The receiver `s` is read after `grow(s.lists[0])` changes it unless the hoist cancels. Killed by accepting
    // only binding and field paths as a passed place, and by dropping the changed-receiver cancel
    // (`changed_by_hoist(0, ..)`): both compile and print `301 3`.
    let src = format!(
        r#"{RNG}{GROW}
struct Shelf {{
    lists: Vec<Vec<int>>,
}}

impl Shelf {{
    fn first_len(self, rng: Rng, k: u64) -> int {{
        rng.below(2)
        self.lists[0].len() as int * 100 + k as int
    }}
}}

fn main() {{
    let mut rng = Rng {{ state: 7 }}
    let mut s = Shelf {{ lists: [[1, 2], [3]] }}
    let r = s.first_len(rng, grow(s.lists[0]) + rng.below(5))
    println("${{r}} ${{s.lists[0].len()}}")
}}
"#
    );
    compiled_never_differs(&src, "201 3\n");
}

#[test]
fn receiver_that_is_not_a_place_cancels_the_hoist() {
    // `Holder::of(list.len())` runs before `grow(list)` in the interpreter. Killed by keeping a receiver that is
    // not a place (it would run after the hoisted argument and see 3 items: `301 3`).
    let src = format!(
        r#"{RNG}{GROW}
struct Holder {{
    n: int,
}}

impl Holder {{
    fn of(n: int) -> Holder {{
        Holder {{ n: n }}
    }}

    fn add(self, rng: Rng, k: u64) -> int {{
        rng.below(2)
        self.n * 100 + k as int
    }}
}}

fn main() {{
    let mut rng = Rng {{ state: 7 }}
    let mut list = [1, 2]
    let r = Holder::of(list.len() as int).add(rng, grow(list) + rng.below(5))
    println("${{r}} ${{list.len()}}")
}}
"#
    );
    compiled_never_differs(&src, "201 3\n");
}
