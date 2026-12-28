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

//! Three programs the interpreter ran and the compiled build rejected (rustc E0308 / E0593):
//!
//! * an element looked up in a list (`xs.find(p) ?? d`, `xs.first() ?? d`) is a reference in Rust and a value in
//!   Windjammer, so a default of its own is applied to a copy of the element;
//! * `text.parse::<T>() ?? d` is a `Result`, whose error the lazy default ignores (`|_| d`);
//! * an integer stored where a wider integer type is declared (`let k: int = (h as u32) >> 28`) is widened there.
//!
//! Every program runs interpreted and compiled, and both print the expected text.

#[path = "common/test_utils.rs"]
mod test_utils;

use std::path::Path;
use std::process::Command;

fn run(cmd: &mut Command) -> Result<String, String> {
    let out = cmd.output().expect("spawn");
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if out.status.success() {
        Ok(stdout)
    } else {
        Err(format!(
            "{stdout}\n{}",
            String::from_utf8_lossy(&out.stderr)
        ))
    }
}

fn compiled(dir: &Path) -> Result<String, String> {
    run(Command::new(test_utils::wj_binary())
        .args(["build", "main.wj", "-o", "out", "--no-cargo"])
        .current_dir(dir))
    .map_err(|e| format!("wj build: {e}"))?;
    let source = dir.join("out/main.rs");
    let program = dir.join("prog");
    run(Command::new("rustc")
        .args(["--edition", "2021", "-A", "warnings", "-o"])
        .arg(&program)
        .arg(&source))
    .map_err(|e| {
        format!(
            "rustc: {e}\n{}",
            std::fs::read_to_string(&source).unwrap_or_default()
        )
    })?;
    run(&mut Command::new(program))
}

/// Runs each `(name, program, expected output)` in both engines.
fn check(cases: &[(&str, &str, &str)]) {
    let mut failures = Vec::new();
    for (name, src, want) in cases {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("main.wj"), src).unwrap();
        let interpreted = run(Command::new(test_utils::wj_binary())
            .args(["run", "--interpret", "main.wj"])
            .current_dir(dir.path()));
        for (engine, got) in [
            ("interpreted", interpreted),
            ("compiled", compiled(dir.path())),
        ] {
            if got.as_deref() != Ok(*want) {
                failures.push(format!("[{name}] {engine}: {got:?}, expected {want:?}"));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

#[test]
fn a_looked_up_element_takes_a_default_of_its_own() {
    check(&[
        (
            "text, literal, variable and computed defaults",
            r#"fn main() {
    let names = ["ann", "bob"]
    let fallback = "none".to_uppercase()
    println("${names.find(|n| n.starts_with("b")) ?? "none"} ${names.find(|n| n.starts_with("z")) ?? "none"}")
    println("${names.find(|n| n.starts_with("z")) ?? fallback} ${fallback}")
    let joined = names.find(|n| n.starts_with("z")) ?? "x" + "y"
    println(joined)
}
"#,
            "bob none\nNONE NONE\nxy",
        ),
        (
            "numbers, and the other lookups",
            r#"fn main() {
    let nums = [1, 5, 9]
    let found = nums.find(|n| n > 4) ?? 0
    let missing = nums.find(|n| n > 40) ?? -1
    println("${found} ${missing + 1}")
    println("${nums.first() ?? 0} ${nums.get(7) ?? -1} ${nums.last() ?? 0} ${nums.filter(|n| n > 1).next() ?? 0}")
    let later = nums.find(|n| n > 4)
    println("${later ?? 0}")
}
"#,
            "5 0\n1 -1 9 5\n5",
        ),
        (
            "a struct, whose one-letter name is no type parameter",
            r#"struct P { name: string, n: int }
fn main() {
    let ps = [P { name: "a", n: 1 }, P { name: "b", n: 2 }]
    let found = ps.find(|p| p.n == 2) ?? P { name: "none", n: 0 }
    let missing = ps.find(|p| p.n == 3) ?? P { name: "none", n: 0 }
    println("${found.name} ${missing.name}")
}
"#,
            "b none",
        ),
        (
            "lists, pieces of text and characters",
            r#"fn main() {
    let rows = [[1, 2], [3]]
    println("${(rows.find(|r| r.len() == 1) ?? []).len()} ${(rows.find(|r| r.len() == 5) ?? [9, 9, 9]).len()}")
    let words = "a bb ccc"
    println("${words.split(" ").find(|w| w.len() > 1) ?? "none"} ${words.split(" ").find(|w| w.len() > 9) ?? "none"}")
    println("${words.chars().find(|c| c == 'b') ?? '?'}")
}
"#,
            "1 3\nbb none\nb",
        ),
        (
            "returned from a function, the default a parameter or a loop variable",
            r#"struct Store { names: Vec<string>, ids: Vec<int> }
impl Store {
    fn name(self, start: string, fallback: string) -> string { self.names.find(|n| n.starts_with(start)) ?? fallback }
    fn id_above(self, k: int) -> int { self.ids.find(|n| n > k) ?? -1 }
}
fn main() {
    let s = Store { names: ["ann", "bob"], ids: [3, 4] }
    println("${s.name("b", "none")} ${s.name("z", "none")} ${s.id_above(3)} ${s.id_above(9)}")
    for n in s.names { println(s.names.find(|m| m == "bob") ?? n) }
}
"#,
            "bob none 4 -1\nbob\nbob",
        ),
        (
            "pieces of text, the default a parameter or a loop variable",
            r#"fn word(s: string, d: string) -> string { s.split(" ").find(|w| w.len() > 1) ?? d }
fn main() {
    println("${word("a bb", "none")} ${word("a b", "none")}")
    for n in ["p", "q"] { println("a b".split(" ").find(|w| w.len() > 1) ?? n) }
}
"#,
            "bb none\np\nq",
        ),
        (
            "items a closure made are values already",
            r#"fn main() {
    let nums = [1, 5, 9]
    println("${nums.map(|n| n * 2).find(|n| n > 4) ?? 0}")
}
"#,
            "10",
        ),
    ]);
}

#[test]
fn a_parsed_number_takes_a_computed_default() {
    check(&[
        (
            "two in one interpolation",
            r#"fn main() {
    let good = "1.5"
    let bad = "x"
    println("${good.parse::<f64>() ?? 0.0} ${bad.parse::<f64>() ?? -1.0}")
    println("${bad.parse::<int>() ?? 2 * 3} ${bad.parse::<int>() ?? 4 * 5}")
}
"#,
            "1.5 -1\n6 20",
        ),
        (
            "bound, and with a call as the default",
            r#"fn eleven() -> int { 11 }
fn main() {
    let v = "x".parse::<f64>() ?? -1.0
    let n = "7".parse::<int>() ?? eleven()
    println("${v} ${n} ${"x".parse::<int>() ?? eleven() + 1}")
}
"#,
            "-1 7 12",
        ),
    ]);
}

#[test]
fn an_integer_is_widened_where_a_wider_type_is_declared() {
    check(&[
        (
            "annotated bindings",
            r#"fn main() {
    let x = 2448378141
    let shifted: int = (x as u32) >> 28
    let whole: int = x as u32
    let sum: int = (x as u32) + 1
    let masked: int = (x as u32) & 15
    let small: u32 = 7
    let half: int = small >> 1
    let short = (300 as u16) >> 2
    let from_short: u64 = short
    println("${shifted} ${whole} ${sum} ${masked} ${half} ${from_short}")
    let negative: int = (-5 as i32) >> 1
    println("${negative}")
}
"#,
            "9 2448378141 2448378142 13 3 75\n-3",
        ),
        (
            "fields, assignments, arguments and returned values",
            r#"struct S { n: int, w: u32 }
fn top(h: int) -> int { (h as u32) >> 28 }
fn top64(h: int) -> u64 { return (h as u32) >> 28 }
fn tenfold(n: int) -> int { n * 10 }
fn next(n: u64) -> u64 { n + 1 }
fn main() {
    let x = 2448378141
    let s = S { n: (x as u32) >> 28, w: 5 }
    let w: int = s.w
    let mut k: int = 0
    k = (x as u32) >> 28
    println("${s.n} ${w} ${k} ${top(x)} ${top64(x)} ${tenfold((x as u32) >> 28)} ${next((x as u32) >> 28)}")
}
"#,
            "9 5 9 9 9 90 10",
        ),
        (
            "a binding with no declared type keeps the narrow width",
            r#"fn main() {
    let k = (2448378141 as u32) << 2
    println("${k}")
}
"#,
            "1203577972",
        ),
    ]);
}
