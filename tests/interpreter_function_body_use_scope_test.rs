//! A `use` inside a function gives that function a module of its own on top of the one it is written in. Every name the
//! `use` does not bind keeps the meaning the enclosing module gives it: its statics, constants, functions, types and
//! literal widths.

#[path = "common/scratch.rs"]
mod scratch;
use scratch::Scratch;
use std::process::Command;

const WJ: &str = env!("CARGO_BIN_EXE_wj");

const PROGRAM: &str = r#"
mod shapes {
    pub struct Row { pub cells: int }

    impl Row {
        pub fn describe(self) -> string { "${self.cells} cells" }
    }

    pub fn wide(n: int) -> Row { Row { cells: n * 10 } }

    pub fn described() -> string {
        use super::half
        let row = Row { cells: half(6) }
        row.describe()
    }
}

struct Row { name: string }

impl Row {
    fn describe(self) -> string { "named ${self.name}" }
}

const LIMITS: Vec<int> = [1, 2, 3]
static mut CALLS: int = 0

fn half(n: int) -> int { n / 2 }

fn push_nine(xs: Vec<int>) -> int {
    xs.push(9)
    xs.len() as int
}

fn low(b: u8) -> u8 { b }

fn work() -> string {
    use self::shapes::wide
    CALLS += 1
    let own = Row { name: "own" }
    let far = wide(4)
    let grown = push_nine(LIMITS)
    let start = 250
    let same = low(start)
    "${own.describe()}, ${far.describe()}, ${grown} of ${LIMITS.len()}, ${start.wrapping_add(10)} after ${same}, call ${CALLS}"
}

fn main() {
    println(shapes::described())
    println(work())
    println(work())
}
"#;

#[test]
fn a_function_body_use_leaves_the_enclosing_modules_names_as_they_are() {
    let scratch = Scratch::new("body_use_scope");
    let program = scratch.path().join("main.wj");
    std::fs::write(&program, PROGRAM).unwrap();
    for engine in ["resolved", "walker"] {
        let out = Command::new(WJ)
            .args(["run", "--interpret", "--no-lint", "--engine", engine])
            .arg(&program)
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            "3 cells\n\
             named own, 40 cells, 4 of 3, 4 after 250, call 1\n\
             named own, 40 cells, 4 of 3, 4 after 250, call 2\n",
            "{engine}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(out.status.success(), "{engine}: {:?}", out.status);
    }
}
