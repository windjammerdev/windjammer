//! f32 bit-exactness: every program of `tests/f32_parity` prints f32 results as `to_bits()` hex and f64 widenings
//! as `{:016x}`; the tree walker, the resolved engine, the resolved engine with every loop eager in machine code
//! (`WJ_JIT_LOOP_HOT=0`) and the COMPILED Rust program (`wj build --no-cargo` + rustc) must print the same bytes
//! (ADR-0030: an agent comparing `wj run` and `wj run --compiled` sees the same bits). Programs use only
//! operations whose f32 result Rust defines exactly (no libm function: those are ledger rows L1/L2).
//! Soundness: `docs/design/interp-f32-units.md`.
//!
//! The `f32_jit_*` programs are pure f32 scalar code (locals, parameters, literals, arithmetic, comparisons, casts and
//! the exact methods): machine code must take every loop and function body of them
//! (`docs/design/interp-soundness/f32-scalars.md`), so the eager run above really is the machine code's answer.
//! `f32_jit_containers.wj` adds f32 stores into and loads from vectors, struct fields and maps
//! (`docs/design/interp-soundness/f32-rows.md`).

#[path = "common/mutant.rs"]
mod mutant;
#[path = "common/scratch.rs"]
mod scratch;
use mutant::Arm;
use scratch::Scratch;
use std::path::{Path, PathBuf};
use std::process::Command;

const WJ: &str = env!("CARGO_BIN_EXE_wj");

fn programs() -> Vec<PathBuf> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/f32_parity");
    let mut v: Vec<PathBuf> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "wj")).collect();
    v.sort();
    v
}

fn interpreted(p: &Path, engine: &str, loop_hot: Option<&str>) -> String {
    let mut c = Command::new(WJ);
    c.env_remove("WJ_JIT_LOOP_HOT");
    if let Some(h) = loop_hot {
        c.env("WJ_JIT_LOOP_HOT", h);
    }
    let o = c.args(["run", "--interpret", "--no-lint", "--engine", engine]).arg(p).stdin(std::process::Stdio::null()).output().unwrap();
    assert!(o.status.success(), "{} ({engine}): {}{}", p.display(), String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).into()
}

fn compiled(p: &Path) -> String {
    let scratch = Scratch::new("f32bits");
    let out = scratch.join("out");
    std::fs::create_dir_all(&out).unwrap();
    let b = Command::new(WJ).args(["build", "--no-cargo", "--no-lint", "-o"]).arg(&out).arg(p).output().unwrap();
    assert!(b.status.success(), "wj build {}: {}", p.display(), String::from_utf8_lossy(&b.stderr));
    let rs = std::fs::read_dir(&out).unwrap().flatten().map(|e| e.path()).find(|f| f.extension().is_some_and(|e| e == "rs")).expect("no .rs emitted");
    let bin = scratch.join("prog");
    let r = Command::new("rustc").args(["--edition", "2021", "-A", "warnings", "-o"]).arg(&bin).arg(&rs).output().unwrap();
    assert!(r.status.success(), "rustc rejected {}: {}", p.display(), String::from_utf8_lossy(&r.stderr));
    let run = Command::new(&bin).output().unwrap();
    String::from_utf8_lossy(&run.stdout).into()
}

#[test]
fn f32_programs_print_the_same_bits_in_every_engine_and_compiled_rust() {
    let progs = programs();
    assert!(!progs.is_empty());
    for p in progs {
        let walker = interpreted(&p, "walker", None);
        let resolved = interpreted(&p, "resolved", None);
        let eager = interpreted(&p, "resolved", Some("0"));
        let rust = compiled(&p);
        assert!(!walker.is_empty(), "{} printed nothing", p.display());
        assert_eq!(walker, rust, "{}: walker differs from compiled Rust", p.display());
        assert_eq!(resolved, rust, "{}: resolved engine differs from compiled Rust", p.display());
        assert_eq!(eager, rust, "{}: eager machine-code loops differ from compiled Rust", p.display());
    }
}

/// `f32::mul_add` rounds once. Every f32 line of `f32_mul_add.wj` differs from the f64 fused result
/// rounded again to f32; the expected bits are pinned so engines and compiled Rust cannot agree on a wrong answer.
#[test]
fn f32_mul_add_rounds_once_in_every_engine_and_compiled_rust() {
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/f32_parity/f32_mul_add.wj");
    let expected =
        "above_tie 3f800001\nnegated bf800001\nodd_below_tie 3f800001\nbelow_one 3f7fffff\n\
                    literal_addend 3f800001\nloop 3f800001\nf64 bc30000000000000\n";
    assert_eq!(compiled(&p), expected, "compiled Rust");
    for (engine, loop_hot) in [
        ("walker", None),
        ("resolved", None),
        ("resolved", Some("0")),
    ] {
        assert_eq!(
            interpreted(&p, engine, loop_hot),
            expected,
            "{engine} (WJ_JIT_LOOP_HOT={loop_hot:?})"
        );
    }
}

/// stderr of the eager machine-code run with `WJ_JIT_DEBUG`: the `[jit]` verdicts and the counter lines.
fn eager_report(p: &Path, arm: Arm) -> (String, String) {
    let mut c = Command::new(WJ);
    arm.apply(c.env_remove("WJ_JIT").env("WJ_JIT_DEBUG", "1").env("WJ_JIT_LOOP_HOT", "0"));
    let o = c.args(["run", "--interpret", "--no-lint", "--engine", "resolved"]).arg(p).stdin(std::process::Stdio::null()).output().unwrap();
    (String::from_utf8_lossy(&o.stdout).into(), String::from_utf8_lossy(&o.stderr).into())
}

fn counter(report: &str, line: &str, name: &str) -> u64 {
    let l = report.lines().find_map(|l| l.strip_prefix(line)).unwrap_or_else(|| panic!("no `{line}` line in:\n{report}"));
    let words: Vec<&str> = l.split_whitespace().collect();
    words.chunks(2).find(|w| w[0] == name).and_then(|w| w.get(1)?.parse().ok()).unwrap_or_else(|| panic!("no `{name}` in `{l}`"))
}

/// The f32 scalar programs run in machine code: no loop or function body of them is refused, and f32 units are
/// compiled. Before f32 was a unit scalar every loop of these programs was `outside the subset`.
#[test]
fn f32_scalar_programs_are_not_refused_by_machine_code() {
    let progs: Vec<PathBuf> = programs().into_iter().filter(|p| p.file_name().unwrap().to_string_lossy().starts_with("f32_jit_")).collect();
    assert!(progs.len() >= 4, "the f32_jit_* programs are missing");
    for p in progs {
        let (_, report) = eager_report(&p, Arm::NONE);
        let refused: Vec<&str> = report.lines().filter(|l| l.contains("outside the subset")).collect();
        assert!(refused.is_empty(), "{}: machine code refused\n{}", p.display(), refused.join("\n"));
        assert_eq!(counter(&report, "[fallback] ", "jitrefused"), 0, "{}: {report}", p.display());
        assert!(counter(&report, "[fast] ", "f32units") > 0, "{}: no f32 unit was compiled\n{report}", p.display());
    }
}

/// f32 fields of a `Vec` of structs are read and written in place through row views
/// (`docs/design/interp-soundness/f32-rows.md`): the pair loops of `f32_row_views.wj` hoist their views, and the only
/// loops machine code declines are the drivers whose other statement is a call or a struct push. Before row views took
/// f32 fields every such access was a helper call and no loop of the program could hoist a view.
#[test]
fn f32_struct_fields_are_read_and_written_through_row_views() {
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/f32_parity/f32_row_views.wj");
    let (_, report) = eager_report(&p, Arm::NONE);
    assert!(counter(&report, "[fast] ", "f32units") > 0, "no f32 unit was compiled\n{report}");
    assert!(counter(&report, "[fast] ", "hoisted") > 0, "no loop hoisted an f32 row view\n{report}");
    assert!(counter(&report, "[fast] ", "rowview") > 0, "f32 fields were not reached through row views\n{report}");
    for l in report.lines().filter(|l| l.contains("outside the subset")) {
        assert!(l.ends_with("1 of its 2 statements run in the closures"), "machine code refused more than a driver loop: {l}");
    }
}

/// Fields of a struct nested in the elements (`v[i].pos.x`) are read and written in place through nested row views
/// (`docs/design/interp-soundness/nested-rows.md`): machine code takes every loop of `f32_nested_rows.wj` marked
/// `in place`, builds views with nested paths and hoists them. Before nested row views every such loop was
/// `outside the subset` (no nested form of a store target, no scalar type for a struct-typed field).
#[test]
fn nested_struct_fields_are_read_and_written_through_row_views() {
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/f32_parity/f32_nested_rows.wj");
    let (_, report) = eager_report(&p, Arm::NONE);
    let src = std::fs::read_to_string(&p).unwrap();
    let marked: Vec<usize> = src.lines().enumerate().filter(|(_, l)| l.ends_with("// in place")).map(|(i, _)| i + 1).collect();
    assert!(marked.len() >= 6, "the `in place` loops are missing");
    // every `[jit]` verdict of the file: (line, compiled). A marked loop has its own verdict, or is part of the unit
    // (a whole function body, an enclosing loop) whose verdict is the nearest one above it
    let verdicts: Vec<(usize, bool)> = report
        .lines()
        .filter(|l| l.starts_with("[jit] "))
        .filter_map(|l| {
            let rest = l.split("f32_nested_rows.wj:").nth(1)?;
            let (n, what) = rest.split_once(": ")?;
            Some((n.parse().ok()?, what == "compiled"))
        })
        .collect();
    for line in marked {
        let unit = verdicts.iter().filter(|(n, _)| *n <= line).max_by_key(|(n, _)| *n);
        assert!(matches!(unit, Some((_, true))), "the loop at line {line} is not machine code\n{report}");
    }
    assert!(counter(&report, "[fast] ", "nestview") > 0, "no row view with a nested path was built\n{report}");
    assert!(counter(&report, "[fast] ", "hoisted") > 0, "no loop hoisted a nested row view\n{report}");
    assert!(counter(&report, "[fast] ", "rowview") > 0, "nested fields were not reached through row views\n{report}");
}

/// Counter `name` of the `[fast]` or `[fallback]` line of `report`, 0 when absent.
fn count(report: &str, name: &str) -> u64 {
    let lines = report.lines().filter_map(|l| l.strip_prefix("[fast] ").or_else(|| l.strip_prefix("[fallback] ")));
    let words: Vec<&str> = lines.flat_map(|l| l.split_whitespace()).collect();
    words.chunks(2).find(|w| w[0] == name).and_then(|w| w.get(1)?.parse().ok()).unwrap_or(0)
}

/// Mutation gate (debug builds): each rounding rule of the f32 lowering left out changes the bits some program prints
/// (`docs/design/interp-soundness/f32-scalars.md`). Each is judged on a run without it that prints the walker's
/// output and takes the counted paths where the mutated code lives (`mutant::killed`).
#[test]
#[cfg(debug_assertions)]
fn every_f32_rounding_rule_is_load_bearing() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for (m, program, paths) in F32_MUTANTS {
        let p = root.join(program);
        let walker = interpreted(&p, "walker", None);
        let what = format!("eager machine code prints the walker's output and takes {paths:?}");
        let reach = |o: &(String, String)| o.0 == walker && !walker.is_empty() && paths.iter().all(|n| count(&o.1, n) > 0);
        mutant::killed(program, m, &|a| eager_report(&p, a), (&what, &reach), &|_, m| m.0 != walker).unwrap_or_else(|e| panic!("{e}"));
    }
}

/// Each f32 mutant of `src/interpreter/resolved/jit` with a program whose output it changes, and the counters
/// (`[fast]`, `[fallback]`) that show the program reaches the mutated code without it.
#[cfg(debug_assertions)]
const F32_MUTANTS: &[(&str, &str, &[&str])] = &[
    (
        "f32noround",
        "tests/f32_parity/f32_jit_casts.wj",
        &["f32units"],
    ),
    (
        "f32endround",
        "tests/f32_parity/f32_jit_scalar_loops.wj",
        &["f32units"],
    ),
    (
        "f32litcmp",
        "tests/engine_parity/jit_f32_open_literals.wj",
        &["f32units"],
    ),
    (
        "f32nearest",
        "tests/f32_parity/f32_jit_fn_units.wj",
        &["f32units", "fnunit"],
    ),
    (
        "f32operand",
        "tests/engine_parity/jit_f32_open_literals.wj",
        &["f32units"],
    ),
    (
        "f32nofold",
        "tests/f32_parity/f32_jit_scalar_loops.wj",
        &["f32units"],
    ),
    (
        "f32cast",
        "tests/f32_parity/f32_jit_casts.wj",
        &["f32units"],
    ),
    // row views of f32 fields (`rows.rs`, `lower_rows.rs`): the cell's width, the rounding of a stored literal, the
    // unique-owner precondition of a view, and its clearing by a closure-run statement
    (
        "f32rowwidth",
        "tests/f32_parity/f32_row_views.wj",
        &["rowview", "hoisted"],
    ),
    (
        "f32rowlit",
        "tests/engine_parity/jit_f32_row_open_literals.wj",
        &["rowview", "f32units"],
    ),
    (
        "rowshared",
        "tests/f32_parity/f32_row_views_tagged.wj",
        &["rowview", "hoisted"],
    ),
    (
        "rowstale",
        "tests/f32_parity/f32_row_views_tagged.wj",
        &["rowview"],
    ),
    // nested row views (`docs/design/interp-soundness/nested-rows.md`): the nested field's place in the view, the
    // unique-owner precondition of a nested struct (in the view and in the helper's store), the clearing of the view
    // when a nested struct is copied out or replaced, and the rounding of a literal stored into a nested f32 cell
    (
        "nestpath",
        "tests/f32_parity/f32_nested_rows_tagged.wj",
        &["nestview"],
    ),
    (
        "nestshare",
        "tests/f32_parity/f32_nested_rows_tagged.wj",
        &["nestview"],
    ),
    (
        "nestwrite",
        "tests/f32_parity/f32_nested_rows_tagged.wj",
        &["nestview"],
    ),
    (
        "rowstale",
        "tests/f32_parity/f32_nested_rows.wj",
        &["rowview"],
    ),
    (
        "f32rowlit",
        "tests/engine_parity/jit_nested_row_open_literals.wj",
        &["rowview", "nestview"],
    ),
    // `for` loops over a vector of structs (`resolved/forloop.rs`, docs/design/interp-soundness/for-in-struct.md): the
    // store of the loop variable into its element when its turn ends, the element read when its turn comes (not when
    // the loop starts), the length read once, a reference iterated by reference, and a held vector iterated as it was
    ("wbskip", "tests/f32_parity/forin_struct.wj", &["forwb"]),
    // (forin_struct.wj takes the reference path too, but no loop there changes what the reference reaches mid-loop)
    (
        "forrefsnap",
        "tests/engine_parity/forin_struct_alias.wj",
        &["forref"],
    ),
    (
        "forsnapref",
        "tests/engine_parity/forin_struct_alias.wj",
        &["forref"],
    ),
    // loads of f32 cells marked known rounded (`docs/design/interp-soundness/f32-cell-rounded.md`): a view over an
    // unrounded cell, the helper's value trusted, an unrounded value stored through a view, an f64 cell marked too
    (
        "f32cellfill",
        "tests/engine_parity/jit_f32_cell_unrounded_tagged.wj",
        &["f32cellround", "rowview"],
    ),
    (
        "f32cellslow",
        "tests/engine_parity/jit_f32_cell_unrounded_tagged.wj",
        &["f32cellround", "rowview"],
    ),
    (
        "f32cellstore",
        "tests/engine_parity/jit_f32_cell_unrounded_tagged.wj",
        &["f32cellround", "rowview"],
    ),
    (
        "f32cellf64",
        "tests/engine_parity/jit_f32_cell_unrounded_tagged.wj",
        &["f32cellround", "rowview"],
    ),
    // the same requirement in the view of a shape with nested structs (`fill_nested`): an element's own unrounded cell
    (
        "nestcellfill",
        "tests/engine_parity/jit_f32_cell_nested_unrounded_tagged.wj",
        &["nestview", "f32cellround"],
    ),
    // a compound `let` declares a slot for a value-pattern name (`docs/design/interp-soundness/declared-type-guards.md`)
    (
        "letvalpat",
        "tests/engine_parity/let_value_pattern_shadow.wj",
        &[],
    ),
    // a reference reaching an unboxed parameter deopts the call to the walker (guard 3)
    (
        "refparamdeopt",
        "tests/engine_parity/param_ref_deopt.wj",
        &["deopt"],
    ),
];

/// Loads of f32 cells are used as f32 operands without a second rounding
/// (`docs/design/interp-soundness/f32-cell-rounded.md`): units of `f32_cell_rounded.wj` are compiled with such loads,
/// through hoisted views. `jit_f32_cell_unrounded.wj` holds an f32-tagged value that is not an f32 in a cell: the
/// engines agree on it (the engine-parity corpus), and no view may make its loops silent about it.
#[test]
fn f32_cell_loads_are_known_rounded_operands() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let p = root.join("tests/f32_parity/f32_cell_rounded.wj");
    let (_, report) = eager_report(&p, Arm::NONE);
    assert!(counter(&report, "[fast] ", "f32cellround") > 0, "no unit used an f32 cell as a known rounded operand\n{report}");
    assert!(counter(&report, "[fast] ", "hoisted") > 0, "no loop hoisted an f32 row view\n{report}");
    let p = root.join("tests/engine_parity/jit_f32_cell_unrounded.wj");
    let walker = interpreted(&p, "walker", None);
    let (eager, report) = eager_report(&p, Arm::NONE);
    assert_eq!(eager, walker, "an unrounded f32 cell reached a load that trusts it\n{report}");
    assert_eq!(interpreted(&p, "resolved", None), walker);
    assert!(counter(&report, "[fast] ", "f32cellround") > 0, "the program's loops were not compiled with trusted loads\n{report}");
}

/// A vector of structs with f32 fields runs as machine code on packed rows, and the call that a hot loop makes at every
/// step runs inside the loop's own machine code (`docs/design/interp-soundness/f32-packed-rows.md`, `inline-step.md`): the
/// two f32 kernels of the scaling benchmark at their smallest size, with the default hotness. The n-body loop is one unit
/// that inlines its step call and enters its fast copy once; before, every step was a call that left and entered machine
/// code again, over boxed fields.
#[test]
fn the_f32_kernels_run_as_machine_code_on_packed_rows() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for (program, inlined) in [("nbodyf32", true), ("ecsf32", false)] {
        let p = root.join(format!("bench/interp/scaling/gen/1x/{program}.wj"));
        let report = default_report(&p);
        let get = |n: &str| counter(&report, "[fast] ", n);
        assert_eq!(
            get("rowpack"),
            1,
            "{program}: its vector is packed once and stays packed\n{report}"
        );
        assert!(
            get("hoisted") > 0 && get("f32cellround") > 0,
            "{program}: no loop ran on the packed rows\n{report}"
        );
        assert_eq!(
            get("stepinline") > 0,
            inlined,
            "{program}: the step call\n{report}"
        );
        if inlined {
            assert_eq!(
                counter(&report, "[fallback] ", "jitrefused"),
                0,
                "{program}: a loop was refused\n{report}"
            );
            // 256 steps in the closures before the loop is hot; every later one stays in machine code
            assert!(
                get("fnunit") < 300,
                "{program}: the step calls still leave the loop's machine code\n{report}"
            );
        }
    }
}

fn default_report(p: &Path) -> String {
    let mut c = Command::new(WJ);
    c.env_remove("WJ_JIT")
        .env_remove("WJ_JIT_LOOP_HOT")
        .env("WJ_JIT_DEBUG", "1");
    let o = Arm::NONE
        .apply(&mut c)
        .args(["run", "--interpret", "--no-lint", "--engine", "resolved"])
        .arg(p)
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    String::from_utf8_lossy(&o.stderr).into()
}

/// The programs of `tests/f32_stops` index out of range in the middle of a hot loop over packed rows. Each breaks one
/// condition of a proof that removes a check or inlines a call, so the check (or the call) must stay and the run must stop
/// where the walker stops, with the same output and the same message.
#[test]
fn loops_that_index_out_of_range_stop_where_the_walker_stops() {
    for (_, name) in STOPS {
        let p = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/f32_stops")
            .join(name);
        let walker = stopped(&p, "walker", None, Arm::NONE);
        assert!(
            walker.1.contains("index out of bounds"),
            "{name}: the walker does not stop: {walker:?}"
        );
        for hot in [None, Some("0")] {
            assert_eq!(
                stopped(&p, "resolved", hot, Arm::NONE),
                walker,
                "{name} (hot {hot:?})"
            );
        }
    }
}

/// (mutant, program): the condition left out, and the program that breaks it.
const STOPS: &[(&str, &str)] = &[
    ("bndfixed", "f32_rows_bound_moves.wj"),
    ("bndinslot", "f32_rows_bound_other.wj"),
    ("exactorder", "step_exact_order.wj"),
    ("exactloop", "step_exact_loop.wj"),
];

/// Mutation gate (debug builds): without its condition, each program of `STOPS` ends with an internal error instead of
/// the walker's (a removed bounds check, or a call left half-done; neither ever passes silently).
#[test]
#[cfg(debug_assertions)]
fn every_condition_of_the_packed_row_proofs_is_load_bearing() {
    for (m, name) in STOPS {
        let p = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/f32_stops")
            .join(name);
        let reach = |o: &(String, String, Option<i32>)| o.1.contains("index out of bounds");
        mutant::killed(
            name,
            m,
            &|a| stopped(&p, "resolved", None, a),
            ("the run stops with the walker's error", &reach),
            &|_, m| m.1.contains("internal: "),
        )
        .unwrap_or_else(|e| panic!("{e}"));
    }
}

/// Stdout, the error up to the locals of the failing frame, and the exit status. (The locals of a frame whose parameter
/// is the caller's own vector are printed one level less deep by the resolved engine, with or without machine code.)
fn stopped(p: &Path, engine: &str, hot: Option<&str>, arm: Arm) -> (String, String, Option<i32>) {
    let mut c = Command::new(WJ);
    arm.apply(c.env_remove("WJ_JIT").env_remove("WJ_JIT_LOOP_HOT"));
    if let Some(h) = hot {
        c.env("WJ_JIT_LOOP_HOT", h);
    }
    let o = c
        .args(["run", "--interpret", "--no-lint", "--engine", engine])
        .arg(p)
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&o.stderr);
    let head = err
        .split("locals in `")
        .next()
        .unwrap_or_default()
        .to_string();
    (
        String::from_utf8_lossy(&o.stdout).into(),
        head,
        o.status.code(),
    )
}

/// The first unit of a loop over packed rows is its fast copy alone. Where that copy cannot be entered, the loop is
/// compiled once more with its slow copy and stays in machine code (`tests/f32_parity/f32_unit_twice.wj`; its output is
/// compared with the walker's and compiled Rust's by the first test of this file).
#[test]
fn a_loop_whose_fast_copy_is_not_entered_is_compiled_again() {
    let report = default_report(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/f32_parity/f32_unit_twice.wj"),
    );
    let again = report
        .lines()
        .filter(|l| l.contains("compiled again with its slow copy"))
        .count();
    assert_eq!(again, 2, "`beyond` and `below`, once each\n{report}");
    assert!(
        counter(&report, "[fast] ", "hoistfail") > 40,
        "the slow copies did not run\n{report}"
    );
    assert_eq!(counter(&report, "[fallback] ", "jitdead"), 0, "{report}");
    // a loop whose fast copy is entered never needs the other one; a bound of a counter that indexes nothing is no length
    for p in [
        "bench/interp/scaling/gen/1x/ecsf32.wj",
        "tests/f32_parity/f32_step_bound.wj",
    ] {
        let report = default_report(&Path::new(env!("CARGO_MANIFEST_DIR")).join(p));
        assert!(
            !report.contains("compiled again") && counter(&report, "[fast] ", "hoisted") > 0,
            "{p}: {report}"
        );
        assert_eq!(counter(&report, "[fast] ", "hoistfail"), 0, "{p}: {report}");
    }
}

/// Random kernels: structs with f32 fields (own and nested), an f64, an int and a bool one, over random values and special
/// ones (zeros of both signs, infinities, a NaN, subnormals, the largest numbers), in single and pair loops, called at
/// every step of a hot loop. The walker, the resolved engine (at its default hotness and with every loop eager) and
/// compiled Rust print the same bits. A result that is a NaN prints as such: which NaN two NaNs make is not specified.
#[test]
fn random_f32_kernels_print_the_same_bits_in_every_engine_and_compiled_rust() {
    let scratch = Scratch::new("f32kernels");
    let mut inlined = 0;
    for seed in 1..=4u64 {
        let p = scratch.join(format!("kernels_{seed}.wj"));
        std::fs::write(&p, random_kernels(seed)).unwrap();
        let rust = compiled(&p);
        assert_eq!(rust.lines().count(), KERNELS, "seed {seed}: {rust}");
        assert_eq!(
            interpreted(&p, "walker", None),
            rust,
            "seed {seed}: walker differs from compiled Rust\n{}",
            random_kernels(seed)
        );
        for hot in [None, Some("0")] {
            assert_eq!(
                interpreted(&p, "resolved", hot),
                rust,
                "seed {seed}: machine code (hot {hot:?}) differs from compiled Rust\n{}",
                random_kernels(seed)
            );
        }
        inlined += counter(&default_report(&p), "[fast] ", "stepinline");
    }
    assert!(
        inlined > 0,
        "no kernel's call was inlined: the test does not reach that code"
    );
}

const KERNELS: usize = 12;

/// A program of `KERNELS` random kernels (deterministic in `seed`).
fn random_kernels(seed: u64) -> String {
    let mut g = Gen(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15));
    let mut src = String::from(KERNEL_PRELUDE);
    let mut main = String::from("fn main() {\n");
    for k in 0..KERNELS {
        let pairs = g.below(2) == 0;
        src += &format!("fn kernel{k}(v: Vec<Row>, c: f32) {{\n    let n = v.len()\n    let mut i = 0\n    while i < n {{\n");
        if pairs {
            src += "        let mut j = i + 1\n        while j < n {\n";
        }
        let (pad, idx): (&str, &[&str]) = if pairs {
            ("            ", &["i", "j"])
        } else {
            ("        ", &["i"])
        };
        for s in 0..3 + g.below(4) {
            let (at, e) = (idx[g.below(idx.len())], g.expr(idx, 3));
            let f = FIELDS[g.below(FIELDS.len())];
            src += &match g.below(6) {
                0 => format!("{pad}let t{s} = {e}\n{pad}v[{at}].{f} = t{s} * 0.5 + v[{at}].{f}\n"),
                1 => format!("{pad}if {e} < {} {{\n{pad}    v[{at}].{f} = {}\n{pad}    v[{at}].k += 1\n{pad}}}\n", g.expr(idx, 1), g.expr(idx, 2)),
                2 => format!("{pad}v[{at}].d = v[{at}].d * 0.5 + ({e}) as f64\n"),
                3 => format!("{pad}v[{at}].on = {e} >= v[{at}].{f}\n{pad}v[{at}].{f} -= 0.1\n"),
                4 => format!("{pad}v[{at}].{f} += {e}\n"),
                _ => format!("{pad}v[{at}].{f} = {e}\n"),
            };
        }
        if pairs {
            src += "            j += 1\n        }\n";
        }
        src += "        i += 1\n    }\n}\n\n";
        main += &format!("    let mut v{k} = make({}, {})\n    let mut s{k} = 0\n    while s{k} < 300 {{\n        kernel{k}(v{k}, 0.{})\n        s{k} += 1\n    }}\n    dump({k}, v{k})\n", 3 + g.below(4), g.below(1000), 1 + g.below(98));
    }
    src + &main + "}\n"
}

const FIELDS: &[&str] = &["x", "y", "in2.x", "in2.y"];

struct Gen(u64);

impl Gen {
    fn below(&mut self, n: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((self.0 >> 33) % n as u64) as usize
    }

    fn place(&mut self, idx: &[&str]) -> String {
        format!(
            "v[{}].{}",
            idx[self.below(idx.len())],
            FIELDS[self.below(FIELDS.len())]
        )
    }

    /// An f32 expression over the fields of the elements `idx`, the parameter `c` and literals.
    fn expr(&mut self, idx: &[&str], depth: usize) -> String {
        if depth == 0 || self.below(5) == 0 {
            return match self.below(6) {
                0 => "c".into(),
                1 => format!("{}.{}", self.below(9), 1 + self.below(999)),
                _ => self.place(idx),
            };
        }
        let (a, b) = (self.expr(idx, depth - 1), self.expr(idx, depth - 1));
        match self.below(8) {
            0 | 1 => format!("({a} + {b})"),
            2 | 3 => format!("({a} - {b})"),
            4 | 5 => format!("({a} * {b})"),
            6 => format!("({a} / {b})"),
            // a field first: the compiler types a method's receiver made of literals alone as f64
            _ => format!("({} * {b}).abs().sqrt()", self.place(idx)),
        }
    }
}

const KERNEL_PRELUDE: &str = "struct In2 {
    x: f32,
    y: f32,
}

struct Row {
    x: f32,
    in2: In2,
    y: f32,
    d: f64,
    k: int,
    on: bool,
}

fn u(b: u32) -> u32 {
    b
}

fn value(s: int) -> f32 {
    let k = s % 13
    if k == 0 { return -0.0 }
    if k == 1 { return f32::from_bits(u(0x7f7fffff)) }
    if k == 2 { return f32::from_bits(u(0x00000003)) }
    if k == 3 && s % 7 == 0 { return f32::from_bits(u(0x7f800000)) }
    if k == 4 && s % 5 == 0 { return f32::from_bits(u(0x7fc00000)) }
    ((s * 7919 % 20011) as f32) * 0.01 - 100.0
}

fn make(n: int, seed: int) -> Vec<Row> {
    let mut v: Vec<Row> = Vec::new()
    let mut i = 0
    let mut s = seed
    while i < n {
        s = (s * 1103515245 + 12345) % 2147483648
        v.push(Row { x: value(s), in2: In2 { x: value(s / 13), y: value(s / 169) }, y: value(s / 2197), d: 0.1, k: i, on: false })
        i += 1
    }
    v
}

fn bits(v: f32) -> int {
    if v != v { return -1 }
    v.to_bits() as int
}

fn dump(tag: int, v: Vec<Row>) {
    let mut h = 7
    for r in v {
        h = (h * 31 + bits(r.x)) % 1000000007
        h = (h * 31 + bits(r.y)) % 1000000007
        h = (h * 31 + bits(r.in2.x)) % 1000000007
        h = (h * 31 + bits(r.in2.y)) % 1000000007
        h = (h * 31 + bits(r.d as f32)) % 1000000007
        h = (h * 31 + r.k) % 1000000007
        if r.on { h += 1 }
    }
    println(\"${tag} ${h} ${bits(v[0].x)} ${bits(v[1].in2.y)} ${v[2].k}\")
}

";
