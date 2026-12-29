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
//! A loop counter stops at the end of its type (SPEC-NUM-002), in a compiled program as in an interpreted one.
//!
//! An untyped counter that meets a declared `usize` in the loop's condition and is an `int` everywhere else has two
//! declared widths. The generated Rust counted in `usize`, went on past the largest `int`, and cast the result back:
//! `while j < n { .. j += 1 } j` returned a negative number where the interpreter stops with an overflow. A comparison no
//! longer decides a type that a declaration already gives (NUM-COMPARE); two integer types are compared by value.

use std::path::Path;
use std::process::{Command, Output};
use tempfile::TempDir;

const WJ: &str = env!("CARGO_BIN_EXE_wj");

fn run(engine: &str, source: &str) -> Output {
    let tmp = TempDir::new().unwrap();
    std::fs::write(tmp.path().join("main.wj"), source).unwrap();
    Command::new(WJ)
        .args(["run", engine, "--no-lint", "main.wj"])
        .current_dir(tmp.path())
        .output()
        .expect("run wj")
}

/// Both engines print `expected`; `stops`: and then panic on an integer overflow.
fn both(source: &str, expected: &str, stops: bool) {
    for engine in ["--interpret", "--compiled"] {
        let o = run(engine, source);
        let err = String::from_utf8_lossy(&o.stderr);
        assert_eq!(
            String::from_utf8_lossy(&o.stdout),
            expected,
            "{engine}:\n{source}\n{err}"
        );
        assert_eq!(
            o.status.code(),
            Some(if stops { 101 } else { 0 }),
            "{engine}:\n{source}\n{err}"
        );
        assert!(
            !stops || err.contains("overflow"),
            "{engine}:\n{source}\n{err}"
        );
    }
}

const WIDTHS: [(&str, &str); 12] = [
    ("int", "9223372036854775807"),
    ("i8", "127"),
    ("i16", "32767"),
    ("i32", "2147483647"),
    ("i64", "9223372036854775807"),
    ("isize", "9223372036854775807"),
    ("u8", "255"),
    ("u16", "65535"),
    ("u32", "4294967295"),
    ("u64", "u64::MAX"),
    ("usize", "usize::MAX"),
    ("i128", "i128::MAX"),
];

/// A function that counts from `start` below the largest value: it prints how often it ran, or stops.
fn counting(name: &str, (ty, top): (&str, &str), start: &str, head: &str, step: &str) -> String {
    format!("fn {name}() {{\n    let top: {ty} = {top}\n    let mut i: {ty} = top - {start}\n    let mut n = 0\n    {head} {{\n        n += 1\n        if n > 5 {{\n            break\n        }}\n        {step}\n    }}\n    println(\"${{i == top}} ${{n}}\")\n}}\n\n")
}

#[test]
fn a_counter_of_every_width_stops_at_its_largest_value() {
    for width in WIDTHS {
        for (start, head, step) in [
            ("2", "while i <= top", "i += 1"),
            ("3", "while i < top", "i += 2"),
            ("2", "loop", "i = i + 1"),
        ] {
            both(
                &format!(
                    "{}fn main() {{\n    println(\"start\")\n    count()\n}}\n",
                    counting("count", width, start, head, step)
                ),
                "start\n",
                true,
            );
        }
    }
}

#[test]
fn a_counter_of_every_width_reaches_its_largest_value() {
    let (mut functions, mut calls) = (String::new(), String::new());
    for (n, width) in WIDTHS.into_iter().enumerate() {
        functions += &counting(&format!("one{n}"), width, "3", "while i < top", "i += 1");
        functions += &counting(&format!("two{n}"), width, "4", "while i != top", "i += 2");
        calls += &format!("    one{n}()\n    two{n}()\n");
    }
    both(
        &format!("{functions}fn main() {{\n{calls}}}\n"),
        &"true 3\ntrue 2\n".repeat(WIDTHS.len()),
        false,
    );
}

#[test]
fn a_range_may_end_at_the_largest_value() {
    // (an `i128` range is left out: the interpreter does not run one yet)
    let (mut functions, mut calls) = (String::new(), String::new());
    for (n, (ty, top)) in WIDTHS.iter().filter(|(ty, _)| *ty != "i128").enumerate() {
        functions += &format!("fn range{n}() {{\n    let top: {ty} = {top}\n    let mut n = 0\n    let mut last: {ty} = 0\n    for i in (top - 2)..=top {{\n        n += 1\n        last = i\n    }}\n    let mut m = 0\n    let mut stepped: {ty} = 0\n    for i in ((top - 5)..=top).step_by(2) {{\n        m += 1\n        stepped = i\n    }}\n    println(\"${{last == top}} ${{n}} ${{top - stepped}} ${{m}}\")\n}}\n\n");
        calls += &format!("    range{n}()\n");
    }
    both(
        &format!("{functions}fn main() {{\n{calls}}}\n"),
        &"true 3 1 3\n".repeat(WIDTHS.len() - 1),
        false,
    );
}

/// `limit` is a `usize` above the largest `int`; the counter starts just below that `int`.
fn past_the_largest_int(items: &str, limit: &str, result: &str, tail: &str) -> String {
    format!("{items}fn run(n: usize) -> {result} {{\n    let mut j = 9223372036854775805\n    let mut k = 0\n    while j < {limit} {{\n        k += 1\n        if k > 5 {{\n            break\n        }}\n        j += 1\n    }}\n    {tail}\n}}\n\nfn main() {{\n    println(\"start\")\n    println(\"${{run(usize::MAX):?}}\")\n}}\n")
}

#[test]
fn an_int_counter_below_a_usize_stops_at_the_largest_int() {
    let own_len = "struct Big {\n    n: usize,\n}\n\nimpl Big {\n    fn len(self) -> usize {\n        self.n\n    }\n}\n\nfn big(n: usize) -> Big {\n    Big { n: n }\n}\n\n";
    let at = "@derive(Debug)\nstruct At {\n    j: int,\n}\n\n";
    let takes = "fn takes(j: int) -> int {\n    j\n}\n\n";
    let cases = [
        ("", "n", "int", "j"),
        ("", "n - 1", "int", "j"),
        ("", "n", "Option<int>", "Some(j)"),
        ("", "n", "Vec<int>", "[j]"),
        ("", "n", "(int, int)", "(j, 0)"),
        ("", "n", "i64", "return j"),
        (takes, "n", "int", "takes(j)"),
        (at, "n", "At", "At { j: j }"),
        (own_len, "big(n).len()", "int", "j"),
    ];
    for (items, limit, result, tail) in cases {
        both(
            &past_the_largest_int(items, limit, result, tail),
            "start\n",
            true,
        );
    }
}

#[test]
fn an_int_counter_below_a_usize_may_go_below_zero() {
    for n in ["usize", "u64", "u32"] {
        both(
            &format!("fn last(n: {n}) -> int {{\n    let mut i = 0\n    while i < n {{\n        i += 1\n    }}\n    i -= 1\n    i\n}}\n\nfn up(n: {n}) -> int {{\n    let mut i = -3\n    while i < n {{\n        i += 1\n    }}\n    i\n}}\n\nfn main() {{\n    println(\"${{last(4)}} ${{last(0)}} ${{up(4)}}\")\n}}\n"),
            "3 -1 4\n",
            false,
        );
    }
}

/// The engine parity programs whose counter must keep its overflow check: each is a shape in which it could be dropped.
#[test]
fn the_counter_shapes_that_keep_their_check_stop_when_compiled() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/engine_parity");
    let mut names: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    names.retain(|n| n.starts_with("jit_ovf_elide") && n.ends_with(".wj"));
    // Rust's borrow rules refuse the first (a closure changes the counter that the loop changes); the second writes `&mut`.
    names.retain(|n| {
        n != "jit_ovf_elide_refused_closure.wj" && n != "jit_ovf_elide_refused_mutref.wj"
    });
    names.sort();
    assert!(names.len() >= 18, "{names:?}");
    for name in names {
        let source = std::fs::read_to_string(dir.join(&name)).unwrap();
        let (i, c) = (run("--interpret", &source), run("--compiled", &source));
        assert_eq!(
            (c.status.code(), String::from_utf8_lossy(&c.stdout)),
            (i.status.code(), String::from_utf8_lossy(&i.stdout)),
            "{name}\n{}",
            String::from_utf8_lossy(&c.stderr)
        );
    }
}

/// SPEC-NUM-012: a comparison is one of the numbers. The expected text is computed here, in `i128`.
#[test]
fn two_integer_types_compare_by_value() {
    let range = |ty: &str| -> (i128, i128) {
        match ty {
            "i32" => (i32::MIN.into(), i32::MAX.into()),
            "int" => (i64::MIN.into(), i64::MAX.into()),
            "u8" => (0, u8::MAX.into()),
            "u32" => (0, u32::MAX.into()),
            _ => (0, u64::MAX.into()),
        }
    };
    let spelled = |ty: &str, v: i128| match v {
        v if v == u64::MAX.into() => format!("{ty}::MAX"),
        v if v == i64::MIN.into() => "-9223372036854775807 - 1".to_string(),
        v => v.to_string(),
    };
    let (mut functions, mut calls, mut expected) = (String::new(), String::new(), String::new());
    for (n, (a, b)) in [
        ("i32", "u32"),
        ("i32", "u64"),
        ("i32", "u8"),
        ("i32", "usize"),
        ("int", "u64"),
        ("int", "usize"),
    ]
    .into_iter()
    .enumerate()
    {
        functions += &format!("fn f{n}(x: {a}, y: {b}) -> string {{\n    \"${{x < y}} ${{x <= y}} ${{x == y}} ${{x != y}} ${{x > y}} ${{y >= x}} ${{y < x}} ${{y == x}}\"\n}}\n\n");
        let mut k = 0;
        for x in [range(a).0, -1, 5, range(a).1] {
            for y in [0, 5, range(b).1] {
                k += 1;
                calls += &format!("    let a{n}_{k}: {a} = {}\n    let b{n}_{k}: {b} = {}\n    println(\"${{f{n}(a{n}_{k}, b{n}_{k})}}\")\n", spelled(a, x), spelled(b, y));
                expected += &format!(
                    "{} {} {} {} {} {} {} {}\n",
                    x < y,
                    x <= y,
                    x == y,
                    x != y,
                    x > y,
                    y >= x,
                    y < x,
                    y == x
                );
            }
        }
    }
    both(
        &format!("{functions}fn main() {{\n{calls}}}\n"),
        &expected,
        false,
    );
}
