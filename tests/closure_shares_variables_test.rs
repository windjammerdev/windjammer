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
//! CLOS-SHARE: a closure works on the variables it names, not on copies. The generated Rust wrote `move |x|` for a closure
//! that changes a captured number, so the closure changed a copy: `v.map(|x| { bump += 1 .. })` left `bump` at 0 in a
//! compiled program and at 3 in an interpreted one, without a message.
//!
//! Every program runs interpreted and compiled. Where Rust's borrow rules cannot express the sharing (the closure is kept
//! while its function goes on using the variable), the build is refused with a Windjammer error that names the variable.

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

fn interpreted(source: &str, expected: &str) {
    let o = run("--interpret", source);
    assert!(
        o.status.success(),
        "interpreted:\n{source}\n{}",
        String::from_utf8_lossy(&o.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&o.stdout),
        expected,
        "interpreted:\n{source}"
    );
}

fn both(source: &str, expected: &str) {
    interpreted(source, expected);
    let o = run("--compiled", source);
    assert!(
        o.status.success(),
        "compiled:\n{source}\n{}",
        String::from_utf8_lossy(&o.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&o.stdout),
        expected,
        "compiled:\n{source}"
    );
}

/// The interpreter shares the variable; the build says that it cannot, and runs nothing.
fn refused_when_compiled(source: &str, expected: &str, code: &str, variable: &str) {
    interpreted(source, expected);
    let o = run("--compiled", source);
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(
        !o.status.success() && o.stdout.is_empty(),
        "compiled:\n{source}\nprinted {}",
        String::from_utf8_lossy(&o.stdout)
    );
    assert!(
        err.contains(code) && err.contains(&format!("`{variable}`")),
        "compiled:\n{source}\n{err}"
    );
}

/// A program whose `main` has a list `v` of 1, 2, 3.
fn with_list(body: &str) -> String {
    format!("fn main() {{\n    let v: Vec<int> = [1, 2, 3]\n{body}\n}}\n")
}

#[test]
fn a_list_method_closure_changes_the_variable_it_names() {
    let cases = [
        ("    let mut n = 0\n    let out: Vec<int> = v.map(|x| {\n        n += 1\n        x + n\n    }).collect()\n    println(\"${out:?} ${n}\")", "[2, 4, 6] 3\n"),
        ("    let mut n: int = 0\n    let out: Vec<int> = v.iter().map(|x| {\n        n += x\n        n\n    }).collect()\n    println(\"${out:?} ${n}\")", "[1, 3, 6] 6\n"),
        ("    let mut n = 0\n    let out: Vec<int> = (0..4).map(|i| {\n        n += i\n        n\n    }).collect()\n    println(\"${out:?} ${n}\")", "[0, 1, 3, 6] 6\n"),
        ("    let mut n = 0\n    let kept = v.filter(|x| {\n        n += 1\n        x > 1\n    }).count()\n    println(\"${kept} ${n}\")", "2 3\n"),
        ("    let mut n = 0\n    let sum = v.iter().fold(0, |a, x| {\n        n += 1\n        a + x\n    })\n    println(\"${sum} ${n}\")", "6 3\n"),
        ("    let mut n = 0\n    let o: Option<int> = Some(4)\n    let r = o.map(|x| {\n        n += 1\n        x + v.len() as int\n    })\n    println(\"${r:?} ${n}\")", "Some(7) 1\n"),
    ];
    for (body, expected) in cases {
        both(&with_list(body), expected);
    }
}

#[test]
fn a_nested_closure_changes_the_outer_variable() {
    both(
        &with_list("    let w: Vec<int> = [10, 20]\n    let mut n = 0\n    let out: Vec<int> = v.map(|x| {\n        let inner: Vec<int> = w.map(|y| {\n            n += 1\n            x * y\n        }).collect()\n        inner.len() as int\n    }).collect()\n    println(\"${out:?} ${n}\")"),
        "[2, 2, 2] 6\n",
    );
    both(
        "fn main() {\n    let mut n = 0\n    let mut outer = || {\n        let mut inner = || {\n            n += 1\n        }\n        inner()\n        inner()\n    }\n    outer()\n    outer()\n    println(\"${n}\")\n}\n",
        "4\n",
    );
}

#[test]
fn a_closure_made_again_in_a_loop_goes_on_with_the_same_variable() {
    both(
        "fn main() {\n    let mut n = 0\n    for i in 0..3 {\n        let v: Vec<int> = [1, 2]\n        let out: Vec<int> = v.map(|x| {\n            n += 1\n            x * 10 + n\n        }).collect()\n        println(\"${i} ${out:?}\")\n    }\n}\n",
        "0 [11, 22]\n1 [13, 24]\n2 [15, 26]\n",
    );
}

#[test]
fn every_kind_of_value_is_shared() {
    both(
        &format!(
            "struct P {{\n    x: int,\n    y: int,\n}}\n\n{}",
            with_list("    let mut p = P { x: 0, y: 0 }\n    let mut t = (0, 1)\n    let mut f = 0.5\n    let mut b: u8 = 1\n    let mut c = 'a'\n    let mut found = false\n    let mut s = \"\"\n    let mut log: Vec<int> = Vec::new()\n    let mut cells: Vec<int> = [0, 0, 0, 0]\n    let out: Vec<int> = v.map(|x| {\n        p.x += x\n        p = P { x: p.x, y: p.y + 1 }\n        t.0 += x\n        t.1 *= x\n        f *= 2.0\n        b += 1\n        c = 'z'\n        if x == 2 {\n            found = true\n        }\n        s.push_str(\"${x},\")\n        log.push(x)\n        cells[x] += 1\n        x + 0\n    }).collect()\n    println(\"${out:?} ${p.x} ${p.y} ${t.0} ${t.1} ${f} ${b} ${c} ${found} ${s} ${log:?} ${cells:?}\")")
        ),
        "[1, 2, 3] 6 3 6 6 4 4 z true 1,2,3, [1, 2, 3] [0, 1, 1, 1]\n",
    );
}

#[test]
fn a_method_or_a_function_that_writes_its_argument_writes_the_shared_variable() {
    let items = "struct P {\n    x: int,\n}\n\nimpl P {\n    fn bump(self) {\n        self.x += 1\n    }\n    fn give(self, n: int) {\n        n += self.x\n    }\n    fn raise(n: int) {\n        n += 3\n    }\n}\n\nfn add_ten(n: int) {\n    n += 10\n}\n\n";
    for (write, expected) in [
        ("p.bump()", "5 0"),
        ("p.give(n)", "2 6"),
        ("add_ten(n)", "2 30"),
        ("P::raise(n)", "2 9"),
    ] {
        let body = format!("    let mut p = P {{ x: 2 }}\n    let mut n = 0\n    let out: Vec<int> = v.map(|x| {{\n        {write}\n        x + 0\n    }}).collect()\n    println(\"${{out:?}} ${{p.x}} ${{n}}\")");
        both(
            &format!("{items}{}", with_list(&body)),
            &format!("[1, 2, 3] {expected}\n"),
        );
    }
    // the type of `p` comes from a function's tuple, and only one of the methods named `bump` writes
    both(
        &format!(
            "struct P {{\n    x: int,\n}}\n\nimpl P {{\n    fn bump(self) {{\n        self.x += 1\n    }}\n}}\n\nstruct Q {{\n    x: int,\n}}\n\nimpl Q {{\n    fn bump(self) -> int {{\n        self.x\n    }}\n}}\n\nfn pair() -> (P, int) {{\n    (P {{ x: 0 }}, 1)\n}}\n\n{}",
            with_list("    let (mut p, k) = pair()\n    let out: Vec<int> = v.map(|x| {\n        p.bump()\n        x + k\n    }).collect()\n    println(\"${out:?} ${p.x}\")")
        ),
        "[2, 3, 4] 3\n",
    );
    // `r` is another way to `n`
    both(
        &with_list("    let mut n = 0\n    let out: Vec<int> = v.map(|x| {\n        let r = &mut n\n        *r += 1\n        x + 0\n    }).collect()\n    println(\"${out:?} ${n}\")"),
        "[1, 2, 3] 3\n",
    );
}

#[test]
fn a_parameter_and_a_local_of_the_same_name_are_told_apart() {
    both(
        "fn total(v: Vec<int>, start: int) -> int {\n    let mut left = start\n    let out: Vec<int> = v.map(|x| {\n        left -= x\n        left\n    }).collect()\n    out.len() as int + left\n}\n\nfn main() {\n    println(\"${total([1, 2], 10)}\")\n    let v: Vec<int> = [1, 2]\n    let mut n = 5\n    let out: Vec<int> = v.map(|x| {\n        let mut n = 0\n        n += x\n        n\n    }).collect()\n    n += 1\n    println(\"${out:?} ${n}\")\n}\n",
        "9\n[1, 2] 6\n",
    );
}

#[test]
fn a_closure_that_is_called_later_sees_and_makes_changes() {
    both(
        "fn main() {\n    let mut n = 0\n    let mut inc = || {\n        n += 1\n    }\n    inc()\n    inc()\n    println(\"${n}\")\n    let mut k = 1\n    let v: Vec<int> = [1, 2, 3]\n    let a = v.filter(|x| x > k).count()\n    k = 2\n    let b = v.filter(|x| x > k).count()\n    println(\"${a} ${b}\")\n}\n",
        "2\n2 1\n",
    );
}

#[test]
fn a_closure_with_a_variable_of_its_own_still_works() {
    both(
        "use std::thread\n\nfn counter() -> Box<dyn FnMut() -> int> {\n    let mut n = 0\n    Box::new(move || {\n        n += 1\n        n\n    })\n}\n\nfn main() {\n    let mut c = counter()\n    println(\"${c()} ${c()}\")\n    let mut fs: Vec<Box<dyn Fn() -> int>> = Vec::new()\n    for i in 0..3 {\n        fs.push(Box::new(|| i))\n    }\n    for f in fs {\n        println(\"${f()}\")\n    }\n    let mut n = 1\n    let h = thread::spawn(|| {\n        let mut twice = || {\n            n += 1\n        }\n        twice()\n        twice()\n        n\n    })\n    println(\"${h.join().unwrap()} ${n}\")\n}\n",
        "1 2\n0\n1\n2\n3 1\n",
    );
}

/// A stored closure takes its own copies when it only seems to share: its parameter `i` and its local `j` are not the
/// loop's variables of those names.
#[test]
fn a_stored_closure_with_its_own_names_shares_nothing() {
    both(
        "fn main() {\n    let mut fs: Vec<Box<dyn Fn(int) -> int>> = Vec::new()\n    let mut i = 0\n    let mut j = 0\n    while i < 3 {\n        let k = i * 10\n        fs.push(Box::new(|i| {\n            let j = 1\n            i + j + k\n        }))\n        i += 1\n        j += 1\n    }\n    for f in fs {\n        println(\"${f(1)}\")\n    }\n    println(\"${i} ${j}\")\n}\n",
        "2\n12\n22\n3 3\n",
    );
}

/// A scoped thread ends before its variables do, so it shares them; a free thread has copies.
#[test]
fn a_scoped_thread_shares_and_a_free_thread_copies() {
    both(
        "use std::thread\n\nfn main() {\n    let mut n = 0\n    let seen = thread::scope(|s| {\n        let h = s.spawn(|| {\n            n += 1\n            n\n        })\n        h.join().unwrap()\n    })\n    println(\"${seen} ${n}\")\n    let h = thread::spawn(|| {\n        n += 5\n        n\n    })\n    println(\"${h.join().unwrap()} ${n}\")\n}\n",
        "1 1\n6 1\n",
    );
}

#[test]
fn a_kept_closure_that_would_need_the_variable_after_its_function_is_refused() {
    refused_when_compiled(
        "struct Holder {\n    f: Box<dyn FnMut() -> int>,\n}\n\nfn main() {\n    let mut n = 0\n    let mut h = Holder { f: Box::new(|| {\n        n += 1\n        n\n    }) }\n    println(\"${(h.f)()} ${(h.f)()}\")\n    println(\"${n}\")\n}\n",
        "1 2\n2\n",
        "WJ0022",
        "n",
    );
    refused_when_compiled(
        "fn main() {\n    let mut fs: Vec<Box<dyn Fn() -> int>> = Vec::new()\n    let mut i = 0\n    while i < 3 {\n        fs.push(Box::new(|| i))\n        i += 1\n    }\n    for f in fs {\n        println(\"${f()}\")\n    }\n}\n",
        "3\n3\n3\n",
        "WJ0016",
        "i",
    );
    refused_when_compiled(
        "fn main() {\n    let v: Vec<int> = [1, 2, 3, 4, 5]\n    let mut cut = 1\n    let lazy = v.filter(|x| x > cut).map(|x| x * 10)\n    cut = 3\n    let seen: Vec<int> = lazy.collect()\n    println(\"${seen:?}\")\n}\n",
        "[40, 50]\n",
        "WJ0016",
        "cut",
    );
    refused_when_compiled(
        "fn main() {\n    let mut n = 0\n    let show = || n\n    let mut add: Box<dyn FnMut(int) -> int> = Box::new(|k| {\n        n += k\n        n\n    })\n    println(\"${add(2)} ${add(3)}\")\n    println(\"${show()}\")\n}\n",
        "2 5\n5\n",
        "WJ0016",
        "n",
    );
    refused_when_compiled(
        "fn main() {\n    let mut n = 0\n    let mut inc = || {\n        n += 1\n    }\n    inc()\n    n += 10\n    inc()\n    println(\"${n}\")\n}\n",
        "12\n",
        "WJ0016",
        "n",
    );
}
