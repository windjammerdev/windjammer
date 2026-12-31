//! What the interpreter remembers about names: a path that names a builtin constant (`Ordering::Relaxed`) and a call of an
//! imported function are resolved once, then served from a cache. Neither may outlive or leave the scope it was resolved
//! in: another module with its own `Ordering`, a REPL redefinition. Every program runs in the
//! tree walker and in the default resolved engine.

use windjammer::interpreter::Interpreter;

/// A fresh interpreter for each engine; the stack is the one `wj run` gives a program.
fn in_both_engines(check: fn(Interpreter)) {
    for resolved in [false, true] {
        std::thread::Builder::new()
            .name(format!("resolved={resolved}"))
            .stack_size(64 << 20)
            .spawn(move || {
                let mut interp = Interpreter::new_capturing();
                interp.set_engine_resolved(resolved);
                check(interp);
            })
            .expect("spawn")
            .join()
            .unwrap_or_else(|_| {
                panic!(
                    "failed with the resolved engine {}",
                    if resolved { "on" } else { "off" }
                )
            });
    }
}

fn run(interp: &mut Interpreter, source: &str) -> String {
    let mut lexer = windjammer::lexer::Lexer::new(source);
    let tokens = lexer.tokenize_with_locations();
    let mut parser = windjammer::parser::Parser::new_with_source(
        tokens,
        "test.wj".to_string(),
        source.to_string(),
    );
    let program = parser.parse().expect("parses");
    interp.run(&program).expect("runs");
    interp.get_output()
}

#[test]
fn shadowed_ordering_in_another_module_is_not_served_from_the_cache() {
    in_both_engines(|mut interp| {
        let src = r#"
use std::sync

mod m {
    pub enum Ordering { Relaxed, Strict }
    pub fn pick() -> int {
        match Ordering::Strict {
            Ordering::Relaxed => 1,
            Ordering::Strict => 2,
        }
    }
}

fn main() {
    let c = Arc::new(AtomicI64::new(0))
    let mut i: int = 0
    while i < 3 {
        c.fetch_add(1, Ordering::Relaxed)
        println("pick={}", m::pick())
        i = i + 1
    }
    println("total={}", c.load(Ordering::Relaxed))
}
"#;
        assert_eq!(run(&mut interp, src), "pick=2\npick=2\npick=2\ntotal=3\n");
    });
}

#[test]
fn rebinding_a_local_named_like_a_cached_path_prefix_is_not_stale() {
    in_both_engines(|mut interp| {
        let src = r#"
use std::sync

fn main() {
    let c = Arc::new(AtomicI64::new(0))
    let mut i: int = 0
    while i < 3 {
        c.fetch_add(1, Ordering::Relaxed)
        i = i + 1
    }
    let Ordering = 7
    println("v={}", Ordering)
    println("total={}", c.load(std::sync::atomic::Ordering::SeqCst))
}
"#;
        assert_eq!(run(&mut interp, src), "v=7\ntotal=3\n");
    });
}

#[test]
fn an_imported_function_called_in_a_loop_keeps_its_own_arguments_and_a_shadowing_local_wins() {
    in_both_engines(|mut interp| {
        let src = r#"
mod util {
    pub fn add(a: int, b: int) -> int { a + b }
    pub fn twice(a: int) -> int { a * 2 }
}
use util::add

fn main() {
    let mut i: int = 0
    let mut acc: int = 0
    while i < 4 {
        acc = add(acc, i)
        i = i + 1
    }
    println("acc={}", acc)
    let add = |a: int, b: int| a * b
    println("shadow={}", add(3, 4))
}
"#;
        assert_eq!(run(&mut interp, src), "acc=6\nshadow=12\n");
    });
}

#[test]
fn a_cached_constant_answers_only_for_the_module_that_resolved_it() {
    in_both_engines(|mut interp| {
        let src = r#"
use std::f64::consts

mod m {
    pub mod consts { pub const PI: f64 = 3.0 }
    pub fn pi() -> f64 { consts::PI }
}

fn main() {
    let mut i: int = 0
    while i < 2 {
        println("${consts::PI > 3.1} ${m::pi()}")
        i = i + 1
    }
}
"#;
        assert_eq!(run(&mut interp, src), "true 3\ntrue 3\n");
    });
}

#[test]
fn a_cached_variant_answers_only_for_the_module_that_resolved_it() {
    in_both_engines(|mut interp| {
        let src = r#"
use std::sync
use std::sync::atomic::Ordering

mod m {
    pub enum Ordering { Strict, Relaxed }
    pub fn pick() -> int {
        let o = Ordering::Relaxed
        match o {
            Ordering::Strict => 1,
            Ordering::Relaxed => 2,
        }
    }
}

fn main() {
    let c = Arc::new(AtomicI64::new(0))
    let mut i: int = 0
    while i < 2 {
        c.fetch_add(1, Ordering::Relaxed)
        println("pick=${m::pick()}")
        i = i + 1
    }
    println("total=${c.load(Ordering::Relaxed)}")
}
"#;
        assert_eq!(run(&mut interp, src), "pick=2\npick=2\ntotal=2\n");
    });
}

fn repl(interp: &mut Interpreter, input: &str) -> Option<String> {
    interp
        .repl_eval(input)
        .unwrap_or_else(|e| panic!("{input}: {}", e.message))
}

#[test]
fn a_repl_redefinition_reaches_a_call_site_that_resolved_the_import() {
    in_both_engines(|mut interp| {
        for item in [
            "mod util { pub fn f() -> int { 1 } }",
            "use util::f",
            "fn go() -> int { f() }",
        ] {
            assert_eq!(repl(&mut interp, item), None);
        }
        assert_eq!(repl(&mut interp, "go()").as_deref(), Some("1"));
        assert_eq!(
            repl(&mut interp, "mod util { pub fn f() -> int { 2 } }"),
            None
        );
        assert_eq!(repl(&mut interp, "go()").as_deref(), Some("2"));
    });
}

#[test]
fn a_repl_alias_replaces_a_cached_constant_path() {
    in_both_engines(|mut interp| {
        assert_eq!(repl(&mut interp, "use std::cmp::Ordering"), None);
        assert_eq!(
            repl(&mut interp, "Ordering::Less == 1.cmp(2)").as_deref(),
            Some("true")
        );
        for item in ["enum Level { Less, More }", "type Ordering = Level"] {
            assert_eq!(repl(&mut interp, item), None);
        }
        let pick = "match Ordering::Less { Level::Less => 7, Level::More => 8 }";
        assert_eq!(repl(&mut interp, pick).as_deref(), Some("7"));
    });
}

/// A `use` typed between statements of one REPL input stays in effect for the next inputs.
#[test]
fn a_use_inside_a_repl_input_outlives_the_input() {
    in_both_engines(|mut interp| {
        assert_eq!(
            repl(&mut interp, "mod util { pub fn f() -> int { 5 } }"),
            None
        );
        assert_eq!(
            repl(&mut interp, "let x = 1\nuse util::f\nf() + x").as_deref(),
            Some("6")
        );
        assert_eq!(repl(&mut interp, "f()").as_deref(), Some("5"));
    });
}
