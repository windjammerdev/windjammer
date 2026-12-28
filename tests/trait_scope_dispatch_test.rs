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

//! Which trait's method `x.m()` runs when a type implements two traits that both provide `m`: the one in scope at the
//! call, whatever brought it there (its declaration, a named import, an alias, a glob, a re-export, a block's `use`),
//! and none (E0034, WJ0214) when two are. Every case is checked three ways: `wj check`, the interpreter, and rustc on
//! the same program in Rust, which is where the expected answers come from. Each runs with the two impls in both
//! orders, since the order must not matter.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};
use tempfile::TempDir;

const WJ: &str = env!("CARGO_BIN_EXE_wj");

/// What a program does.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Want {
    /// Prints this number.
    Prints(i64),
    /// Two traits in scope answer: E0034.
    Ambiguous,
    /// The same, except that rustc still only warns (`ambiguous_glob_imported_traits`, a future error).
    AmbiguousGlobs,
}
use Want::{Ambiguous, AmbiguousGlobs, Prints};

struct Case {
    name: &'static str,
    /// Imports and items at the top of the program, beside `a::Port`, `b::Port` and `T`, which implements both.
    items: &'static str,
    /// The body of `main`, where `t` is a `T`; it prints one number. `a::Port::id` is 1 and `b::Port::id` is 2.
    main: &'static str,
    want: Want,
}

const CALL: &str = "println(\"${t.id()}\")";

const CASES: &[Case] = &[
    Case { name: "a glob beside an aliased import", items: "use a::*\nuse b::Port as BPort", main: CALL, want: Ambiguous },
    Case { name: "two globs", items: "use a::*\nuse b::*", main: CALL, want: AmbiguousGlobs },
    Case { name: "a named import hides a glob's trait of that name", items: "use a::*\nuse b::Port", main: CALL, want: Prints(2) },
    Case { name: "a named import hides the other glob's trait", items: "use a::Port\nuse b::*", main: CALL, want: Prints(1) },
    Case { name: "one glob, the first trait", items: "use a::*", main: CALL, want: Prints(1) },
    Case { name: "one glob, the second trait", items: "use b::*", main: CALL, want: Prints(2) },
    Case { name: "one named import, the second trait", items: "use b::Port", main: CALL, want: Prints(2) },
    Case { name: "one aliased import, the second trait", items: "use b::Port as Q", main: CALL, want: Prints(2) },
    Case { name: "an item of the program hides a glob's trait", items: "use a::*\nuse b::Port as BPort\nstruct Port { q: int }", main: CALL, want: Prints(2) },
    Case { name: "one trait by glob and by alias", items: "use a::*\nuse a::Port as APort", main: CALL, want: Prints(1) },
    Case {
        name: "a glob of a module that re-exports both under new names",
        items: "mod p {\n    pub use super::a::Port as One\n    pub use super::b::Port as Two\n}\nuse p::*",
        main: CALL,
        want: Ambiguous,
    },
    Case { name: "a glob of a module that re-exports one under a new name", items: "mod p {\n    pub use super::b::Port as Two\n}\nuse p::*", main: CALL, want: Prints(2) },
    Case {
        name: "globs that re-export through each other",
        items: "mod p {\n    pub use super::q::*\n    pub use super::a::*\n}\nmod q {\n    pub use super::p::*\n    pub use super::b::Port as Two\n}\nuse q::*",
        main: CALL,
        want: Ambiguous,
    },
    Case {
        name: "a module's private import is not in its glob",
        items: "mod p {\n    use super::a::Port\n    pub fn z() -> int { 0 }\n}\nuse p::*\nuse b::Port as BPort",
        main: CALL,
        want: Prints(2),
    },
    Case {
        name: "a module's private glob is not in its glob",
        items: "mod p {\n    use super::a::*\n    pub fn z() -> int { 0 }\n}\nuse p::*\nuse b::Port as BPort",
        main: CALL,
        want: Prints(2),
    },
    Case {
        name: "`use super::*` brings the parent's own imports",
        items: "use a::*\nuse b::Port as BPort\nmod inner {\n    use super::*\n    pub fn go(t: T) -> int { t.id() }\n}",
        main: "println(\"${inner::go(t)}\")",
        want: Ambiguous,
    },
    Case {
        name: "`use super::*` brings the parent's one aliased trait",
        items: "use b::Port as BPort\nmod inner {\n    use super::*\n    pub fn go(t: T) -> int { t.id() }\n}",
        main: "println(\"${inner::go(t)}\")",
        want: Prints(2),
    },
    Case { name: "aliased imports in the body", items: "", main: "use a::Port as A\nuse b::Port as B\nprintln(\"${t.id()}\")", want: Ambiguous },
    Case { name: "a glob in the body beside the module's import", items: "use b::Port as BPort", main: "use a::*\nprintln(\"${t.id()}\")", want: Ambiguous },
    Case { name: "one import in the body", items: "", main: "use b::Port\nprintln(\"${t.id()}\")", want: Prints(2) },
    Case { name: "an import after the call, in the same block", items: "", main: "println(\"${t.id()}\")\nuse b::Port", want: Prints(2) },
    Case { name: "an import in a block that has ended", items: "use a::Port", main: "if t.n == 1 {\n    use b::Port as B\n}\nprintln(\"${t.id()}\")", want: Prints(1) },
    Case { name: "an import in an inner block", items: "use a::Port", main: "if t.n == 0 {\n    use b::Port as B\n    println(\"${t.id()}\")\n}", want: Ambiguous },
    Case { name: "a closure's parameter", items: "use b::Port", main: "let f = |x: T| x.id()\nprintln(\"${f(t)}\")", want: Prints(2) },
    Case { name: "a tuple binding", items: "use b::Port", main: "let (x, y) = (t, 1)\nprintln(\"${x.id()}\")", want: Prints(2) },
    Case { name: "an element of a list", items: "use b::*", main: "let v = [t]\nprintln(\"${v[0].id()}\")", want: Prints(2) },
    Case { name: "self in the type's own method", items: "use b::Port\nimpl T {\n    fn w(self) -> int { self.id() }\n}", main: "println(\"${t.w()}\")", want: Prints(2) },
    Case { name: "a hot loop (machine code)", items: "use b::*", main: "let mut s = 0\nfor i in 0..5000 {\n    s = s + t.id()\n}\nprintln(\"${s}\")", want: Prints(10000) },
    Case {
        name: "a type parameter's bound, with both traits in scope",
        items: "use a::Port as A\nuse b::Port as B\nfn go<P: B>(p: P) -> int { p.id() }",
        main: "println(\"${go(t)}\")",
        want: Prints(2),
    },
    Case {
        name: "a type parameter's bound by path, with the other trait in scope",
        items: "use a::Port\nfn go<P: b::Port>(p: P) -> int { p.id() }",
        main: "println(\"${go(t)}\")",
        want: Prints(2),
    },
    Case {
        name: "a type parameter's where clause",
        items: "use a::Port as A\nuse b::Port as B\nfn go<P>(p: P) -> int where P: B { p.id() }",
        main: "println(\"${go(t)}\")",
        want: Prints(2),
    },
    Case {
        name: "a supertrait of a type parameter's bound",
        items: "use a::Port as A\nmod c {\n    use super::T\n    use super::b::Port\n    pub trait Sub: Port {}\n    impl Sub for T {}\n}\nfn go<P: c::Sub>(p: P) -> int { p.id() }",
        main: "println(\"${go(t)}\")",
        want: Prints(2),
    },
];

const TRAITS: &str = "mod a {\n    pub trait Port {\n        fn id(&self) -> int\n    }\n}\nmod b {\n    pub trait Port {\n        fn id(&self) -> int\n    }\n}\nstruct T { n: int }\n";
const IMPL_A: &str = "mod m1 {\n    use super::T\n    use super::a::Port\n    impl Port for T {\n        fn id(self) -> int { 1 }\n    }\n}\n";
const IMPL_B: &str = "mod m2 {\n    use super::T\n    use super::b::Port\n    impl Port for T {\n        fn id(self) -> int { 2 }\n    }\n}\n";

/// The program of a case, with the two impls in either order.
fn program(c: &Case, b_first: bool) -> String {
    let impls = if b_first {
        [IMPL_B, IMPL_A]
    } else {
        [IMPL_A, IMPL_B]
    }
    .concat();
    let main = c.main.replace('\n', "\n    ");
    format!(
        "{TRAITS}{impls}{}\nfn main() {{\n    let t = T {{ n: 0 }}\n    {main}\n}}\n",
        c.items
    )
}

/// The same program in Rust: statements and signatures end in `;`, `int` is `i64`, `println` is the macro, impls borrow.
fn in_rust(wj: &str) -> String {
    let mut out = String::from("#![allow(dead_code, unused)]\n");
    for line in wj.lines() {
        let (indent, code) = line.split_at(line.len() - line.trim_start().len());
        let mut code = code
            .replace("fn id(self)", "fn id(&self)")
            .replace("(self) ->", "(&self) ->");
        if let Some(value) = code
            .strip_prefix("println(\"${")
            .and_then(|c| c.strip_suffix("}\")"))
        {
            code = format!("println!(\"{{}}\", {value})");
        }
        if code.starts_with("struct ") {
            out.push_str("#[derive(Clone, Copy)]\n");
            code = code
                .replace(" { ", " { pub ")
                .replacen("struct", "pub struct", 1);
        }
        let ends_open = code.is_empty() || code.ends_with('{') || code.ends_with('}');
        let binds = code.starts_with("let ");
        let imports = code.starts_with("use ") || code.starts_with("pub use ");
        out.push_str(indent);
        out.push_str(
            &code
                .split_inclusive(|ch: char| !ch.is_alphanumeric())
                .map(|w| match w.strip_prefix("int") {
                    Some(rest) if rest.chars().all(|ch| !ch.is_alphanumeric()) => {
                        format!("i64{rest}")
                    }
                    _ => w.to_string(),
                })
                .collect::<String>(),
        );
        out.push_str(if imports || binds || !ends_open {
            ";\n"
        } else {
            "\n"
        });
    }
    out
}

fn wj(dir: &Path, args: &[&str]) -> (Output, String) {
    let o = Command::new(WJ)
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    let s = format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    );
    (o, s)
}

fn prints(o: &Output, n: i64) -> bool {
    o.status.success() && String::from_utf8_lossy(&o.stdout).trim() == n.to_string()
}

/// Every case in both impl orders, through `verdict` (`Some`: what went wrong).
fn every_case(verdict: impl Fn(&Case, &Path, &str) -> Option<String> + Sync) -> Vec<String> {
    let jobs: Vec<(&Case, bool)> = CASES.iter().flat_map(|c| [(c, false), (c, true)]).collect();
    std::thread::scope(|s| {
        let workers: Vec<_> = jobs
            .chunks(jobs.len().div_ceil(4))
            .map(|part| {
                let verdict = &verdict;
                s.spawn(move || {
                    let mut wrong = Vec::new();
                    for (c, b_first) in part {
                        let d = TempDir::new().unwrap();
                        if let Some(w) = verdict(c, d.path(), &program(c, *b_first)) {
                            wrong.push(format!(
                                "{} (b first: {b_first}), want {:?}:\n{w}",
                                c.name, c.want
                            ));
                        }
                    }
                    wrong
                })
            })
            .collect();
        workers
            .into_iter()
            .flat_map(|w| w.join().unwrap())
            .collect()
    })
}

#[test]
fn wj_check_and_the_interpreter_pick_the_trait_in_scope() {
    let wrong = every_case(|c, dir, src| {
        fs::write(dir.join("main.wj"), src).unwrap();
        let (check, cs) = wj(dir, &["check", "main.wj"]);
        let (ran, rs) = wj(dir, &["run", "--interpret", "main.wj"]);
        let ok = match c.want {
            Prints(n) => check.status.success() && prints(&ran, n),
            Ambiguous | AmbiguousGlobs => {
                !check.status.success()
                    && cs.contains("WJ0214")
                    && !ran.status.success()
                    && rs.contains("E0034")
            }
        };
        (!ok).then(|| format!("check: {cs}\nrun: {rs}\nprogram:\n{src}"))
    });
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

#[test]
fn rustc_gives_every_expected_answer() {
    let wrong = every_case(|c, dir, src| {
        let (file, bin) = (dir.join("main.rs"), dir.join("main.out"));
        fs::write(&file, in_rust(src)).unwrap();
        let o = Command::new("rustc")
            .args(["--edition=2021", "-o"])
            .arg(&bin)
            .arg(&file)
            .output()
            .unwrap();
        let s = String::from_utf8_lossy(&o.stderr);
        let ok = match c.want {
            Prints(n) => o.status.success() && prints(&Command::new(&bin).output().unwrap(), n),
            Ambiguous => s.contains("E0034"),
            AmbiguousGlobs => s.contains("ambiguous_glob_imported_traits"),
        };
        (!ok).then(|| format!("rustc: {s}\nprogram:\n{}", in_rust(src)))
    });
    assert!(
        wrong.is_empty(),
        "{} wrong:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// The same rules across files: `ports.wj` re-exports the two traits, each under a name of its own.
#[test]
fn a_glob_of_another_file_brings_its_re_exported_traits() {
    let files = |imports: &str| {
        let d = TempDir::new().unwrap();
        let w = |name: &str, s: &str| {
            let p = d.path().join(name);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, s).unwrap();
        };
        w(
            "wj.toml",
            "[package]\nname = \"ports_app\"\nversion = \"0.1.0\"\n",
        );
        w(
            "src/audio.wj",
            "pub trait Port {\n    fn id(&self) -> int\n}\n",
        );
        w(
            "src/video.wj",
            "pub trait Port {\n    fn id(&self) -> int\n}\n",
        );
        w(
            "src/ports.wj",
            "pub use crate::audio::Port as Audio\npub use crate::video::Port as Video\n",
        );
        w("src/screen.wj", "pub use crate::video::Port as Video\n");
        w("src/device.wj", "use crate::audio::Port as Audio\nuse crate::video::Port as Video\n\npub struct Device { pub n: int }\n\nimpl Audio for Device {\n    fn id(self) -> int { 1 }\n}\n\nimpl Video for Device {\n    fn id(self) -> int { 2 }\n}\n");
        w("src/main.wj", &format!("mod audio\nmod video\nmod ports\nmod screen\nmod device\n\nuse crate::device::Device\n{imports}\nfn main() {{\n    let d = Device {{ n: 0 }}\n    println(\"${{d.id()}}\")\n}}\n"));
        d
    };
    let d = files("use crate::ports::*\n");
    let (check, cs) = wj(d.path(), &["check", "."]);
    let (ran, rs) = wj(d.path(), &["run", "--interpret", "."]);
    assert!(
        !check.status.success() && cs.contains("WJ0214") && cs.contains("E0034"),
        "{cs}"
    );
    assert!(!ran.status.success() && rs.contains("E0034"), "{rs}");
    let d = files("use crate::screen::*\n");
    let (check, cs) = wj(d.path(), &["check", "."]);
    let (ran, rs) = wj(d.path(), &["run", "--interpret", "."]);
    assert!(check.status.success(), "{cs}");
    assert!(prints(&ran, 2), "{rs}");
}
