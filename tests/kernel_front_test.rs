//! The kernel front end (`src/kernel`): a valid-kernel corpus (saxpy and a tree reduction) builds the
//! typed kernel AST with no findings and prints the golden dump, and each device-subset rule rejects its
//! case and accepts its near-miss (the cases are shared with the diagnostics suite). Device code reads a module
//! `const` of plain data and rejects a `static` or an undeclared name (WJ0305). A file with a kernel stays in every
//! host pass, device code included: host and device code still report WJ0173 and WJ0051 in `wj check` and stop the
//! build gates, and only an unresolved kernel-prelude name inside a device unit (each unit's own extent) is explained.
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
    let program = parser
        .parse()
        .unwrap_or_else(|e| panic!("does not parse: {e}\n{src}"));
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
    assert!(
        found.is_empty(),
        "the valid-kernel corpus was rejected:\n{}",
        found.join("\n")
    );
    let names: Vec<&str> = out.units.iter().map(|u| u.name.as_str()).collect();
    assert_eq!(
        names,
        ["saxpy", "reduce", "combine"],
        "entries in file order, then the device functions they reach"
    );
    let got = kernel::dump(&out.units);
    let golden = root().join("tests/kernel_front/corpus.dump.txt");
    if std::env::var("UPDATE_GOLDEN").is_ok() {
        std::fs::write(&golden, &got).unwrap();
        return;
    }
    let want = std::fs::read_to_string(&golden)
        .unwrap_or_else(|e| panic!("{}: {e} (run with UPDATE_GOLDEN=1)", golden.display()));
    assert_eq!(
        got,
        want,
        "typed kernel AST dump differs from {}",
        golden.display()
    );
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
    let out = front(
        "fn main() {\n    let xs = vec![1, 2, 3]\n    println(\"${xs.len()}\")\n}\n",
        None,
    );
    assert!(out.units.is_empty() && out.findings.is_empty());
}

/// Each rule: the case fires its code (with a true span) and only it; the near-miss has no findings.
fn rule(stem: &str, code: &str) {
    let bad = front(&case(&format!("{stem}.wj")), None);
    assert_eq!(codes(&bad), [code], "{stem}: {:?}", bad.findings);
    assert!(
        bad.findings.iter().all(|f| f.span.is_some()),
        "{stem}: a finding without a span"
    );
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
    assert!(
        codes(&front(src, None)).contains(&"WJ0300"),
        "a `Vec` local in a kernel was accepted"
    );
}

#[test]
fn kernel_front_checks_the_device_functions_a_kernel_reaches() {
    // the heap type sits in a plain function; the kernel that calls it makes it device code
    let src = "fn helper(xs: Vec<f32>) -> f32 {\n    xs[0]\n}\n\n@kernel\nfn run(x: f32) -> f32 {\n    x\n}\n\n@kernel\nfn uses(x: f32) -> f32 {\n    helper2(x)\n}\n\nfn helper2(x: f32) -> f32 {\n    let s = \"no\"\n    x\n}\n";
    let out = front(src, None);
    assert_eq!(
        codes(&out),
        ["WJ0301"],
        "only the reached device function is checked: {:?}",
        out.findings
    );
}

#[test]
fn kernel_front_reports_mutual_recursion_once() {
    let src = "fn ping(n: u32) -> u32 {\n    pong(n)\n}\n\nfn pong(n: u32) -> u32 {\n    ping(n)\n}\n\n@kernel\nfn start(n: u32) -> u32 {\n    ping(n)\n}\n";
    let out = front(src, None);
    assert_eq!(codes(&out), ["WJ0303"], "{:?}", out.findings);
    assert!(
        out.findings[0].message.contains("`pong` calls `ping`"),
        "{}",
        out.findings[0].message
    );
}

// ---------- module-level names in device code ----------

#[test]
fn kernel_front_reads_a_module_const_of_plain_data() {
    let src = "const SCALE: f32 = 2.0\nconst TAPS: [f32; 3] = [0.25, 0.5, 0.25]\n\n@kernel\nfn scale(x: f32) -> f32 {\n    x * SCALE + TAPS[1u32]\n}\n";
    let out = front(src, None);
    assert!(
        out.findings.is_empty(),
        "a `const` of a scalar or a fixed array was rejected: {:?}",
        out.findings
    );
    let dump = kernel::dump(&out.units);
    assert!(
        dump.contains("(const SCALE : f32)"),
        "the const read is typed by its declaration:\n{dump}"
    );
    assert!(
        dump.contains("(const TAPS : [f32; 3])"),
        "the const array read is typed by its declaration:\n{dump}"
    );
}

#[test]
fn kernel_front_rejects_a_module_const_outside_plain_data() {
    let string = front("const LABEL: string = \"lane\"\n\n@kernel\nfn tag(x: u32) -> u32 {\n    let s = LABEL\n    x\n}\n", None);
    assert_eq!(codes(&string), ["WJ0301"], "{:?}", string.findings);
    let enum_const = front("enum Op {\n    Sum,\n    Max,\n}\n\nconst MODE: Op = Op::Sum\n\n@kernel\nfn pick(x: u32) -> u32 {\n    let m = MODE\n    x\n}\n", None);
    assert_eq!(codes(&enum_const), ["WJ0305"], "{:?}", enum_const.findings);
    assert!(
        enum_const.findings[0]
            .message
            .contains("module `const` `MODE`"),
        "{}",
        enum_const.findings[0].message
    );
}

#[test]
fn kernel_front_rejects_a_module_static() {
    let out = front(
        "static mut COUNTER: u32 = 0\n\n@kernel\nfn bump(x: u32) -> u32 {\n    x + COUNTER\n}\n",
        None,
    );
    assert_eq!(codes(&out), ["WJ0305"], "{:?}", out.findings);
    assert!(
        out.findings[0]
            .message
            .contains("module `static` `COUNTER`"),
        "{}",
        out.findings[0].message
    );
    assert!(
        out.findings[0].span.is_some(),
        "the finding points at the read"
    );
}

#[test]
fn kernel_front_rejects_a_name_device_code_does_not_declare() {
    let bad = front(
        "@kernel\nfn shift(x: u32) -> u32 {\n    x + offset\n}\n",
        None,
    );
    assert_eq!(codes(&bad), ["WJ0305"], "{:?}", bad.findings);
    assert!(
        bad.findings[0].message.contains("`offset`"),
        "{}",
        bad.findings[0].message
    );
    // near-miss: the same name declared as a local
    let good = front(
        "@kernel\nfn shift(x: u32) -> u32 {\n    let offset = 3u32\n    x + offset\n}\n",
        None,
    );
    assert!(good.findings.is_empty(), "{:?}", good.findings);
}

// ---------- the host/device boundary of a kernel file ----------

/// Host code with untrusted data reaching a command (WJ0173) and a local changed without `mut` (WJ0051), in one file
/// with an empty kernel. `KERNEL_AT` marks where the kernel goes.
const HOST_WITH_KERNEL: &str = "\
use std::fs
use std::process

KERNEL_AT

fn main() {
    let name = fs::read_to_string(\"user.txt\").unwrap_or(\"\")
    let count = 0
    count = count + 1
    let out = process::run(\"echo hello ${name}\")
    println(\"${out} ${count}\")
}
";

const EMPTY_KERNEL: &str = "@kernel\nfn idle() {\n}";

fn line_of(src: &str, needle: &str) -> usize {
    src.lines()
        .position(|l| l.contains(needle))
        .map(|i| i + 1)
        .unwrap_or_else(|| panic!("{needle} not in\n{src}"))
}

/// (code, line) of the diagnostics of `codes` that `wj check` reports for `src`.
fn check_lines(src: &str, codes: &[&str]) -> BTreeSet<(String, usize)> {
    windjammer::check::check_sources(
        std::path::Path::new("."),
        &[("k.wj".to_string(), src.to_string())],
    )
    .iter()
    .filter(|d| codes.contains(&d.code.as_str()))
    .filter_map(|d| {
        d.primary_span
            .as_ref()
            .map(|s| (d.code.clone(), s.line_start))
    })
    .collect()
}

#[test]
fn kernel_front_a_kernel_does_not_exempt_its_file_from_the_host_checks() {
    // the kernel before the host code, then after it
    for src in [
        HOST_WITH_KERNEL.replace("KERNEL_AT", EMPTY_KERNEL),
        format!(
            "{}\n{EMPTY_KERNEL}\n",
            HOST_WITH_KERNEL.replace("KERNEL_AT\n", "")
        ),
    ] {
        let want = BTreeSet::from([
            ("WJ0173".to_string(), line_of(&src, "process::run")),
            ("WJ0051".to_string(), line_of(&src, "count = count + 1")),
        ]);
        assert_eq!(
            check_lines(&src, &["WJ0173", "WJ0051"]),
            want,
            "host findings of a file with a kernel:\n{src}"
        );
        // and exactly what the same file reports without the decorator (same lines: the decorator becomes a comment)
        let plain = src.replace("@kernel", "// kernel");
        assert_eq!(
            check_lines(&plain, &["WJ0173", "WJ0051"]),
            want,
            "the file without its kernel:\n{plain}"
        );
    }
}

/// Write `src` as the only file of a program and run the build gates (`wj build` / `wj test`): why they stopped,
/// and the diagnostics they printed.
fn build_gates(src: &str) -> (Result<(), String>, Vec<String>) {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("main.wj");
    std::fs::write(&file, src).unwrap();
    let program = windjammer::check::Program::at(&file).unwrap();
    let mut printed = Vec::new();
    let stopped = windjammer::check::build_gates::stop(&program, &mut |d| printed.push(d))
        .map_err(|e| e.to_string());
    (stopped, printed)
}

fn build_stops(src: &str) -> Result<(), String> {
    build_gates(src).0
}

#[test]
fn kernel_front_a_kernel_does_not_exempt_its_file_from_the_build_gates() {
    let src = HOST_WITH_KERNEL.replace("KERNEL_AT", EMPTY_KERNEL);
    let err =
        build_stops(&src).expect_err("a host local changed without `mut` passed the build gates");
    assert!(err.contains("without `mut`"), "{err}");
    // with the `mut` written, the build stops on the taint flow instead
    let err = build_stops(&src.replace("let count = 0", "let mut count = 0"))
        .expect_err("a host taint flow passed the build gates");
    assert!(err.contains("untrusted data"), "{err}");
}

/// Everything `wj check` reports for `src` (one file).
fn check_all(src: &str) -> Vec<windjammer::diagnostics::Diagnostic> {
    windjammer::check::check_sources(
        std::path::Path::new("."),
        &[("k.wj".to_string(), src.to_string())],
    )
}

#[test]
fn kernel_front_host_checks_explain_only_the_kernel_prelude() {
    // the kernel calls the prelude, which the host passes do not declare: what they cannot find of it is explained,
    // and the host code after it is still checked
    let src = "@kernel\nfn fill(dst: Buffer<f32>) {\n    let i = lane_id()\n    dst[i] = 1.0\n    barrier(Scope::Group)\n}\n\nfn main() {\n    let x = 1\n    x = 2\n    println(\"${x}\")\n}\n";
    let found = check_all(src);
    let kernel_end = line_of(src, "barrier(") + 1;
    let in_kernel: Vec<String> = found
        .iter()
        .filter(|d| {
            d.is_error()
                && d.primary_span
                    .as_ref()
                    .is_some_and(|s| s.line_start <= kernel_end)
        })
        .map(|d| format!("{} {}", d.code, d.message))
        .collect();
    assert!(
        in_kernel.is_empty(),
        "host passes reported the kernel prelude: {in_kernel:?}"
    );
    let host: Vec<(String, usize)> = found
        .iter()
        .filter(|d| d.code == "WJ0051")
        .filter_map(|d| {
            d.primary_span
                .as_ref()
                .map(|s| (d.code.clone(), s.line_start))
        })
        .collect();
    assert_eq!(
        host,
        [("WJ0051".to_string(), line_of(src, "x = 2"))],
        "{found:?}"
    );
}

#[test]
fn kernel_front_a_prelude_name_outside_device_code_is_still_unresolved() {
    // host code is not device code: `lane_id` there is a function nobody declares
    let src = "@kernel\nfn fill(dst: Buffer<f32>) {\n    dst[lane_id()] = 1.0\n}\n\nfn main() {\n    let i = lane_id()\n    println(\"${i}\")\n}\n";
    let found = check_all(src);
    let host_line = line_of(src, "let i = lane_id()");
    assert!(
        found.iter().any(|d| d.code == "WJ0002"
            && d.primary_span
                .as_ref()
                .is_some_and(|s| s.line_start == host_line)),
        "`lane_id` in host code was explained away: {found:?}"
    );
}

#[test]
fn kernel_front_an_undeclared_name_in_device_code_is_still_unresolved() {
    // only the prelude's names are explained: a device helper calling a function nobody declares keeps its WJ0002
    let src = "fn scale(x: u32) -> u32 {\n    missing_scale(x)\n}\n\n@kernel\nfn fill(dst: Buffer<u32>) {\n    let i = lane_id()\n    dst[i] = scale(i)\n}\n\nfn main() {}\n";
    let found = check_all(src);
    let line = line_of(src, "missing_scale(x)");
    assert!(
        found.iter().any(|d| d.code == "WJ0002"
            && d.primary_span
                .as_ref()
                .is_some_and(|s| s.line_start == line)),
        "an undeclared function in device code was explained away: {found:?}"
    );
}

#[test]
fn kernel_front_a_one_line_host_item_after_a_kernel_is_checked() {
    // the kernel's extent ends at its closing `}`: the host function on the next line keeps its findings
    let src = "use std::fs\nuse std::process\n\n@kernel\nfn fill(dst: Buffer<f32>) {\n    dst[lane_id()] = 1.0\n}\nfn main() { process::run(fs::read_to_string(\"u.txt\").unwrap_or(\"\")) }\n";
    let found = check_all(src);
    let line = line_of(src, "fn main()");
    assert!(
        found.iter().any(|d| d.code == "WJ0173"
            && d.primary_span
                .as_ref()
                .is_some_and(|s| s.line_start == line)),
        "the host one-liner after a kernel lost its WJ0173: {found:?}"
    );
    // and a prelude name there is host code's: still unresolved
    let src = "@kernel\nfn fill(dst: Buffer<f32>) {\n    dst[lane_id()] = 1.0\n}\nfn host_lane() -> u32 { lane_id() }\n\nfn main() {\n    println(\"${host_lane()}\")\n}\n";
    let found = check_all(src);
    let line = line_of(src, "fn host_lane()");
    assert!(
        found.iter().any(|d| d.code == "WJ0002"
            && d.primary_span
                .as_ref()
                .is_some_and(|s| s.line_start == line)),
        "the host one-liner after a kernel was taken for device code: {found:?}"
    );
}

#[test]
fn kernel_front_a_device_helper_signature_is_device_code() {
    // an undecorated helper a kernel reaches: `Buffer<T>` in its signature is the prelude's, on its first line
    let src = "fn store(dst: Buffer<f32>, i: u32) {\n    dst[i] = 1.0\n}\n\n@kernel\nfn fill(dst: Buffer<f32>) {\n    store(dst, lane_id())\n}\n\nfn main() {}\n";
    let errors = |src: &str| -> Vec<String> {
        check_all(src)
            .iter()
            .filter(|d| d.is_error())
            .map(|d| {
                format!(
                    "{} {} {:?}",
                    d.code,
                    d.message,
                    d.primary_span.as_ref().map(|s| s.line_start)
                )
            })
            .collect()
    };
    assert!(
        errors(src).is_empty(),
        "host passes reported the kernel prelude in a device helper: {:?}",
        errors(src)
    );
    // a one-line helper directly after another item: its first (and only) line is its own
    let src = "fn main() {}\nfn lane() -> u32 { lane_id() }\n@kernel\nfn fill(dst: Buffer<u32>) {\n    dst[lane()] = 1u32\n}\n";
    assert!(
        errors(src).is_empty(),
        "the first line of a device helper was taken for host code: {:?}",
        errors(src)
    );
}

/// WJ0051 inside a kernel, and inside a helper that both `main` and a kernel call.
const DEVICE_WITHOUT_MUT: &str = "\
fn bump(x: u32) -> u32 {
    let total = x
    total = total + 1u32
    total
}

@kernel
fn count(dst: Buffer<u32>) {
    let n = 0u32
    n = n + 1u32
    dst[lane_id()] = bump(n)
}

fn main() {
    println(\"${bump(1u32)}\")
}
";

#[test]
fn kernel_front_device_code_gets_the_host_mutability_check() {
    let want = BTreeSet::from([
        (
            "WJ0051".to_string(),
            line_of(DEVICE_WITHOUT_MUT, "total = total + 1u32"),
        ),
        (
            "WJ0051".to_string(),
            line_of(DEVICE_WITHOUT_MUT, "n = n + 1u32"),
        ),
    ]);
    assert_eq!(
        check_lines(DEVICE_WITHOUT_MUT, &["WJ0051"]),
        want,
        "wj check on device code"
    );
    let (stopped, printed) = build_gates(DEVICE_WITHOUT_MUT);
    assert!(
        stopped.is_err(),
        "device code changing a local without `mut` passed the build gates"
    );
    for (_, line) in &want {
        assert!(
            printed
                .iter()
                .any(|d| d.contains("WJ0051") && d.contains(&format!(".wj:{line}:"))),
            "the build gates did not print WJ0051 at line {line}: {printed:?}"
        );
    }
    // near-miss: with the `mut`s written, nothing of WJ0051 is left
    let fixed = DEVICE_WITHOUT_MUT
        .replace("let total", "let mut total")
        .replace("let n", "let mut n");
    assert!(check_lines(&fixed, &["WJ0051"]).is_empty());
}
