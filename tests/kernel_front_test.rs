//! The kernel front end (`src/kernel`): a valid-kernel corpus (saxpy and a tree reduction) builds the
//! typed kernel AST with no findings and prints the golden dump, and each device-subset rule rejects its
//! case and accepts its near-miss (the cases are shared with the diagnostics suite).
//!
//! Run: `cargo test --release --test all -- kernel_front`. Regenerate the dump golden with
//! `UPDATE_GOLDEN=1`. Mutation check: `scripts/verify-kernel-front-mutations.sh`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use windjammer::kernel::{self, Facts, Output};
use windjammer::lexer::Lexer;
use windjammer::parser::Parser;

/// saxpy over a struct of parameters, and a per-lane tree reduction that picks its combine step with a
/// payload-free `match`.
const CORPUS: &str = "\
struct Params {
    a: f32,
    n: u32,
}

@kernel
fn saxpy(p: Params, x: Buffer<f32>, y: Buffer<f32>) {
    let i = lane_id()
    if i < p.n {
        y[i] = p.a * x[i] + y[i]
    }
}

enum Op {
    Sum,
    Max,
}

fn combine(mode: Op, a: f32, b: f32) -> f32 {
    let mut r = a
    match mode {
        Op::Sum => {
            r = a + b
        }
        Op::Max => {
            if b > a {
                r = b
            }
        }
    }
    r
}

@kernel
fn reduce(mode: Op, input: Buffer<f32>, result: Buffer<f32>) {
    let base = lane_id() * 8u32
    let mut acc: [f32; 8] = [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]
    for i in 0u32..8u32 {
        acc[i] = input[base + i]
    }
    let mut width = 4u32
    for step in 0u32..3u32 {
        for i in 0u32..width {
            acc[i] = combine(mode, acc[i], acc[i + width])
        }
        width = width / 2u32
    }
    barrier(Scope::Group)
    result[lane_id()] = acc[0]
}
";

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// Parse with the span log on (as `wj check` does) and run the front end.
fn front(src: &str, facts: Option<&Facts>) -> Output {
    let tokens = Lexer::new(src).tokenize_with_locations();
    let mut parser = Parser::new(tokens);
    parser.enable_span_log();
    let program = parser.parse().unwrap_or_else(|e| panic!("does not parse: {e}\n{src}"));
    let spans = parser.span_snapshot();
    kernel::check(&program, &spans, facts)
}

fn codes(out: &Output) -> Vec<&'static str> {
    out.findings.iter().map(|f| f.code).collect()
}

fn case(name: &str) -> String {
    let p = root().join("tests/diagnostics/cases").join(name);
    std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

#[test]
fn kernel_front_corpus_has_no_findings_and_matches_its_dump() {
    let out = front(CORPUS, None);
    let found: Vec<String> = out.findings.iter().map(|f| f.render()).collect();
    assert!(found.is_empty(), "the valid-kernel corpus was rejected:\n{}", found.join("\n"));
    let names: Vec<&str> = out.units.iter().map(|u| u.name.as_str()).collect();
    assert_eq!(names, ["saxpy", "reduce", "combine"], "entries in file order, then the device functions they reach");
    let got = kernel::dump(&out.units);
    let golden = root().join("tests/kernel_front/corpus.dump.txt");
    if std::env::var("UPDATE_GOLDEN").is_ok() {
        std::fs::write(&golden, &got).unwrap();
        return;
    }
    let want = std::fs::read_to_string(&golden).unwrap_or_else(|e| panic!("{}: {e} (run with UPDATE_GOLDEN=1)", golden.display()));
    assert_eq!(got, want, "typed kernel AST dump differs from {}", golden.display());
}

#[test]
fn kernel_front_reads_written_parameters_from_the_facts() {
    let mut written = BTreeMap::new();
    written.insert("saxpy".to_string(), BTreeSet::from(["y".to_string()]));
    written.insert("reduce".to_string(), BTreeSet::from(["result".to_string()]));
    let facts = Facts { written };
    let out = front(CORPUS, Some(&facts));
    let access = |unit: &str, param: &str| {
        let u = out.units.iter().find(|u| u.name == unit).unwrap();
        u.params.iter().find(|p| p.name == param).unwrap().access
    };
    use windjammer::kernel::ast::Access;
    assert_eq!(access("saxpy", "y"), Access::Written);
    assert_eq!(access("saxpy", "x"), Access::Read);
    assert_eq!(access("reduce", "result"), Access::Written);
    assert_eq!(access("reduce", "input"), Access::Read);
    // no facts for `combine`: unknown, never guessed
    assert_eq!(access("combine", "a"), Access::Unknown);
}

#[test]
fn kernel_front_files_without_kernels_are_not_checked() {
    let out = front("fn main() {\n    let xs = vec![1, 2, 3]\n    println(\"${xs.len()}\")\n}\n", None);
    assert!(out.units.is_empty() && out.findings.is_empty());
}

/// Each rule: the case fires its code (with a true span) and only it; the near-miss has no findings.
fn rule(stem: &str, code: &str) {
    let bad = front(&case(&format!("{stem}.wj")), None);
    assert_eq!(codes(&bad), [code], "{stem}: {:?}", bad.findings);
    assert!(bad.findings.iter().all(|f| f.span.is_some()), "{stem}: a finding without a span");
    let good = front(&case(&format!("{stem}_ok.wj")), None);
    assert!(good.findings.is_empty(), "{stem}_ok: {:?}", good.findings);
}

#[test]
fn kernel_front_rejects_heap_types() {
    rule("kernel_heap", "WJ0300");
}

#[test]
fn kernel_front_rejects_strings() {
    rule("kernel_string", "WJ0301");
}

#[test]
fn kernel_front_rejects_trait_objects_and_function_pointers() {
    rule("kernel_trait_object", "WJ0302");
}

#[test]
fn kernel_front_rejects_recursion() {
    rule("kernel_recursion", "WJ0303");
}

#[test]
fn kernel_front_rejects_panics() {
    rule("kernel_panic", "WJ0304");
}

#[test]
fn kernel_front_rejects_what_is_outside_the_device_subset() {
    rule("kernel_not_device", "WJ0305");
}

#[test]
fn kernel_front_rejects_a_heap_allocation_inside_a_kernel_body() {
    let src = "@kernel\nfn fill(n: u32) -> u32 {\n    let xs: Vec<u32> = Vec::new()\n    n\n}\n";
    assert!(codes(&front(src, None)).contains(&"WJ0300"), "a `Vec` local in a kernel was accepted");
}

#[test]
fn kernel_front_checks_the_device_functions_a_kernel_reaches() {
    // the heap type sits in a plain function; the kernel that calls it makes it device code
    let src = "fn helper(xs: Vec<f32>) -> f32 {\n    xs[0]\n}\n\n@kernel\nfn run(x: f32) -> f32 {\n    x\n}\n\n@kernel\nfn uses(x: f32) -> f32 {\n    helper2(x)\n}\n\nfn helper2(x: f32) -> f32 {\n    let s = \"no\"\n    x\n}\n";
    let out = front(src, None);
    assert_eq!(codes(&out), ["WJ0301"], "only the reached device function is checked: {:?}", out.findings);
}

#[test]
fn kernel_front_reports_mutual_recursion_once() {
    let src = "fn ping(n: u32) -> u32 {\n    pong(n)\n}\n\nfn pong(n: u32) -> u32 {\n    ping(n)\n}\n\n@kernel\nfn start(n: u32) -> u32 {\n    ping(n)\n}\n";
    let out = front(src, None);
    assert_eq!(codes(&out), ["WJ0303"], "{:?}", out.findings);
    assert!(out.findings[0].message.contains("`pong` calls `ping`"), "{}", out.findings[0].message);
}
