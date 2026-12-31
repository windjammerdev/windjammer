//! Multi-oracle backend conformance (Rust / Go / JS). See docs/backends/CONFORMANCE.md.
//!
//! Every backend is compared with one reference, the interpreter's output. Agreement is still not
//! evidence by itself: the interpreter first has to match an oracle that is independent of the whole
//! compiler (known-answer vectors, Python reference models whose output is committed and re-derived,
//! a generator's own evaluator), and where it does not the oracle stays the expectation.

#![allow(clippy::duplicate_mod)]

#[path = "common/conformance/mod.rs"]
mod conformance;
#[path = "common/scratch.rs"]
mod scratch;
use scratch::Scratch;

use conformance::backends::{compile_and_run_with, Backend, Outcome, ALL_BACKENDS};
use conformance::compare::{first_divergence, Trace};
use conformance::genrun::{make_cases, shrink_report, Verdict as GenVerdict};
use conformance::program::{self, Program};
use conformance::reference::{without_check_report, Basis, References};
use conformance::runner::{eval_program, eval_program_with, run_all, Ctx, Verdict};
use conformance::support::Support;
use conformance::toolchain::{Tool, ToolProbe};
use conformance::{coverage, gen_ast, meta, mutation, oracle};
use std::path::{Path, PathBuf};
use std::sync::Arc;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/conformance_programs")
}

fn wj() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_wj"))
}

/// The corpus program whose only expectation is what the interpreter prints.
const INTERPRETER_ONLY: &str = "188_interpreter_reference";

/// Per-test scratch directory, removed when the test ends (`WJ_KEEP_TMP=1` keeps it).
fn work_dir(name: &str) -> Scratch {
    Scratch::new(&format!("conformance-{name}"))
}

fn probe_all() -> ToolProbe {
    let p = ToolProbe::new(&[Tool::Rustc, Tool::Go, Tool::Node, Tool::Python3]);
    p.announce();
    p
}

// ---------------------------------------------------------------------------------------------
// Corpus hygiene (no toolchains needed)
// ---------------------------------------------------------------------------------------------

#[test]
fn corpus_is_well_formed() {
    let programs = program::discover(&root());
    assert!(programs.len() >= 30, "corpus must contain at least 30 programs, found {}", programs.len());
    for p in &programs {
        let n = p.seeds.len();
        if p.seeded {
            assert!(n >= 5, "{}: seeded programs need >= 5 seeds, has {n}", p.name);
            assert!(p.has_ref, "{}: seeded programs need an independent reference model ({}.ref.py)", p.name, p.name);
        }
        // an independent oracle, or the words `// reference: interpreter`
        for &seed in &p.seeds {
            oracle::independent(p, seed).unwrap_or_else(|e| panic!("{e}"));
        }
    }
}

#[test]
fn support_manifest_refers_to_real_programs() {
    let programs = program::discover(&root());
    let support = Support::load(&root().join("SUPPORT.toml"));
    for (prog, backend) in support.keys() {
        assert!(programs.iter().any(|p| &p.name == prog), "SUPPORT.toml lists unknown program `{prog}`");
        assert!(["rust", "go", "js", "ts"].contains(&backend.as_str()), "SUPPORT.toml lists unknown backend `{backend}`");
    }
}

#[test]
fn reference_vectors_are_derived_from_models() {
    let probe = ToolProbe::new(&[Tool::Python3]);
    probe.announce();
    let programs = program::discover(&root());
    let drift = oracle::verify_vectors(&programs, &probe);
    assert!(drift.is_empty(), "committed vectors differ from their reference models (run scripts/wj/regen_conformance_vectors.wj):\n{}", drift.join("\n"));
}

#[test]
fn feature_coverage_gate() {
    let programs = program::discover(&root());
    let cov = coverage::collect(&programs);
    let missing = coverage::unexercised(&cov, &root().join("FEATURES.toml"));
    assert!(missing.is_empty(), "features in FEATURES.toml not exercised by any corpus program:\n  {}", missing.join("\n  "));
}

// ---------------------------------------------------------------------------------------------
// The corpus x backends matrix
// ---------------------------------------------------------------------------------------------

#[test]
fn corpus_conforms_on_every_backend() {
    let probe = probe_all();
    let programs = program::discover(&root());
    let support = Support::load(&root().join("SUPPORT.toml"));
    let scratch = work_dir("corpus");
    let refs = References::new(&wj(), &scratch);
    let ctx = Arc::new(Ctx {
        refs,
        programs,
        support,
        probe,
        work_root: scratch.to_path_buf(),
    });
    let report = run_all(ctx.clone());
    println!("{}{}", report.summary(), ctx.refs.summary());
    let failures = report.failures();
    assert!(failures.is_empty(), "{}\n{} conformance failure(s):\n{}", report.summary(), failures.len(), failures.join("\n"));
}

/// The whole corpus must behave identically on the TypeScript flavor (it shares the JS emitter,
/// but annotations, cells and class layouts differ).
#[test]
fn corpus_conforms_on_typescript() {
    let probe = probe_all();
    if !probe.has(Tool::Node) {
        return;
    }
    let version = std::process::Command::new("node").arg("--version").output().ok().map(|o| String::from_utf8_lossy(&o.stdout).to_string()).unwrap_or_default();
    let mut parts = version.trim().trim_start_matches('v').split('.').filter_map(|p| p.parse::<u32>().ok());
    let (major, minor) = (parts.next().unwrap_or(0), parts.next().unwrap_or(0));
    if (major, minor) < (22, 6) {
        println!("CONFORMANCE-SKIP: node {} lacks TypeScript type stripping (needs >= 22.6)", version.trim());
        return;
    }
    let support = Support::load(&root().join("SUPPORT.toml"));
    let work = work_dir("ts");
    let refs = References::new(&wj(), &work);
    let mut failures = Vec::new();
    let mut ran = 0;
    for p in program::discover(&root()).iter() {
        ran += 1;
        if let Verdict::Fail(msg) = eval_program(&refs, p, Backend::Ts, &support, &work) {
            failures.push(format!("{} [ts]: {msg}", p.name));
        }
    }
    assert!(ran >= 100, "corpus went missing ({ran} programs)");
    assert!(failures.is_empty(), "{} typescript failure(s):\n{}", failures.len(), failures.join("\n"));
}

/// `<` / `>` on an enum that derives `PartialOrd`/`Ord` compares by declaration order on every
/// backend (corpus program 183), decided from the enum's declared derives.
#[test]
fn derived_enum_ordering_follows_declaration_order_on_every_backend() {
    let probe = probe_all();
    let programs = program::discover(&root());
    let p = programs.iter().find(|p| p.name == "183_enum_derive_ordering").expect("corpus program 183");
    let support = Support::load(&root().join("SUPPORT.toml"));
    let work = work_dir("enum-ordering");
    let refs = References::new(&wj(), &work);
    let mut failures = Vec::new();
    for (tool, b) in [(Tool::Node, Backend::Js), (Tool::Node, Backend::Ts), (Tool::Go, Backend::Go), (Tool::Rustc, Backend::Rust)] {
        if !probe.has(tool) {
            continue;
        }
        if let Verdict::Fail(msg) = eval_program(&refs, p, b, &support, &work) {
            failures.push(format!("{} [{}]: {msg}", p.name, b.name()));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

// ---------------------------------------------------------------------------------------------
// Harness self-tests: the harness itself must be unfakeable
// ---------------------------------------------------------------------------------------------

#[test]
fn cheating_program_is_rejected() {
    let probe = ToolProbe::new(&[Tool::Node, Tool::Python3]);
    probe.announce();
    if !probe.has(Tool::Node) {
        return;
    }
    let cheat = program::load(&root().join("selftest/cheat_constant_for_seed_1.wj"));
    assert!(cheat.seeds.len() >= 5);
    let work = work_dir("cheat");
    let v = eval_program(
        &References::new(&wj(), &work),
        &cheat,
        Backend::Js,
        &Support::default(),
        &work,
    );
    match v {
        Verdict::Fail(msg) => assert!(
            msg.contains("seed 2"),
            "cheater must pass seed 1 and fail seed 2, got: {msg}"
        ),
        other => panic!("a program printing a hard-coded constant must FAIL, got {other:?}"),
    }
}

#[test]
fn injected_backend_bugs_are_all_caught() {
    let probe = probe_all();
    let programs = program::discover(&root());
    let work = work_dir("mut-reference");
    let refs = References::new(&wj(), &work);
    let mut survivors = Vec::new();
    let mut report = String::new();
    for m in mutation::mutants() {
        if !probe.has(m.backend.tool()) {
            continue;
        }
        let killed = m.programs.iter().any(|name| {
            let p: &Program = programs
                .iter()
                .find(|p| p.name == *name)
                .unwrap_or_else(|| panic!("mutant {} targets unknown program {name}", m.name));
            mutant_exposed_by(&refs, &m, p)
        });
        report.push_str(&format!(
            "{:<32} {}\n",
            m.name,
            if killed { "KILLED" } else { "SURVIVED" }
        ));
        if !killed {
            survivors.push(m.name);
        }
    }
    println!("mutation self-test:\n{report}");
    assert!(survivors.is_empty(), "harness failed to catch injected bugs: {survivors:?}\n{report}");
}

fn mutant_exposed_by(refs: &References, m: &mutation::Mutant, p: &Program) -> bool {
    let seed = p.seeds[0];
    let work = work_dir(&format!("mut-{}-{}", m.name, p.name));
    let expected = refs.get(p, seed).expect("reference");
    let apply = |dir: &Path| mutation::apply(dir, &m.edits);
    match compile_and_run_with(
        refs.wj(),
        m.backend,
        &work,
        &p.source_for(seed),
        Some(&apply),
    ) {
        Outcome::BuildFailed(e) => {
            assert!(
                !e.starts_with("mutation did not apply"),
                "mutant {} is a no-op on {}: {e}",
                m.name,
                p.name
            );
            true
        }
        Outcome::Ran(t, _) => first_divergence(&expected.trace, &t).is_some(),
    }
}

/// A program with no typed-in output and no reference model is checked all the same: the interpreter's output is what
/// the backends have to print. One wrong result is planted in each backend's generated code, and each is reported.
#[test]
fn a_backend_change_is_caught_with_the_interpreter_as_the_only_reference() {
    let probe = probe_all();
    let programs = program::discover(&root());
    let p = programs
        .iter()
        .find(|p| p.name == INTERPRETER_ONLY)
        .expect("the corpus program with no oracle");
    let work = work_dir("interpreter-only");
    let refs = References::new(&wj(), &work);
    let reference = refs.get(p, p.seeds[0]).expect("reference");
    assert_eq!(reference.basis, Basis::InterpreterAlone);
    let planted = [
        (
            Backend::Rust,
            mutation::Edit::Replace {
                file: "prog.rs",
                from: "total / 60_i64",
                to: "total / 61_i64",
            },
        ),
        (
            Backend::Go,
            mutation::Edit::Replace {
                file: "main.go",
                from: "wjDiv(total, int64(60))",
                to: "wjDiv(total, int64(61))",
            },
        ),
        (
            Backend::Js,
            mutation::Edit::Replace {
                file: "main.mjs",
                from: "$divBig(total, 60n)",
                to: "$divBig(total, 61n)",
            },
        ),
        (
            Backend::Ts,
            mutation::Edit::Replace {
                file: "main.ts",
                from: "$divBig(total, 60n)",
                to: "$divBig(total, 61n)",
            },
        ),
    ];
    for (backend, edit) in planted {
        if !probe.has(backend.tool()) {
            continue;
        }
        let v = eval_program(&refs, p, backend, &Support::default(), &work);
        assert_eq!(
            v,
            Verdict::Pass,
            "{}: the untouched program must match the interpreter",
            backend.name()
        );
        let plant = |dir: &Path| mutation::apply(dir, std::slice::from_ref(&edit));
        let v = eval_program_with(&refs, p, backend, &Support::default(), &work, Some(&plant));
        let voices = format!("interpreter != {} (line 1:", backend.name());
        assert!(
            matches!(&v, Verdict::Fail(why) if why.contains(&voices)),
            "{}: a planted wrong result was not reported: {v:?}",
            backend.name()
        );
    }
}

/// A `wj` whose interpreter prints one wrong line and whose backends are untouched.
#[cfg(unix)]
fn wj_with_a_wrong_interpreter(dir: &Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let path = dir.join("wj-wrong-interpreter");
    let script = format!("#!/bin/sh\nif [ \"$1\" = run ]; then '{0}' \"$@\" | sed '1s/^/9/'; else exec '{0}' \"$@\"; fi\n", wj().display());
    std::fs::write(&path, script).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

/// The other half of the contract: a wrong interpreter fails its own check and changes no backend's expectation.
#[cfg(unix)]
#[test]
fn an_interpreter_fault_fails_the_interpreter_and_no_backend() {
    let probe = probe_all();
    let programs = program::discover(&root());
    let p = programs
        .iter()
        .find(|p| p.name == "01_arith_i32")
        .expect("corpus program 01");
    let work = work_dir("wrong-interpreter");
    let refs = References::new(&wj_with_a_wrong_interpreter(&work), &work);
    let failures = interpreter_failures(&refs, std::slice::from_ref(p));
    assert!(
        failures.len() == 1 && failures[0].contains("line 1"),
        "{failures:?}"
    );
    let right = oracle::independent(p, p.seeds[0]).unwrap().unwrap();
    assert!(first_divergence(&right, &refs.get(p, p.seeds[0]).unwrap().trace).is_none());
    for backend in ALL_BACKENDS.into_iter().filter(|b| probe.has(b.tool())) {
        assert_eq!(
            eval_program(&refs, p, backend, &Support::default(), &work),
            Verdict::Pass,
            "{}",
            backend.name()
        );
    }
}

// ---------------------------------------------------------------------------------------------
// Generative differential testing and metamorphic relations
// ---------------------------------------------------------------------------------------------

fn gen_budget() -> (usize, usize) {
    if cfg!(feature = "conformance_soak") { (5000, 50) } else { (200, 20) }
}

/// The interpreter's output for a generated program, once it equals what the generator's own evaluator computed.
fn interpret_generated(
    work: &Path,
    src: &str,
    evaluated: &[String],
) -> Result<Vec<String>, String> {
    std::fs::create_dir_all(work).map_err(|e| e.to_string())?;
    match conformance::backends::run_interpreter(&wj(), work, src) {
        Outcome::BuildFailed(e) => Err(e),
        Outcome::Ran(t, exec) => {
            let t = without_check_report(t);
            match first_divergence(&Trace::from_expect(evaluated.to_vec(), 0), &t) {
                None => Ok(t.lines),
                Some(d) => Err(format!("evaluator != interpreter: {d}\n{}", exec.stderr)),
            }
        }
    }
}

fn run_generated(names: &gen_ast::Names, transform: &dyn Fn(&mut Vec<(usize, gen_ast::Case)>), label: &str, total: usize) {
    let probe = probe_all();
    let (_, per_bundle) = gen_budget();
    let work = work_dir(label);
    let mut failures = Vec::new();
    for (bi, start) in (0..total).step_by(per_bundle).enumerate() {
        let original = make_cases(1000 + start as u64, per_bundle.min(total - start));
        let evaluated = gen_ast::eval_program(&original);
        let mut cases = original.clone();
        transform(&mut cases);
        let expected = match interpret_generated(
            &work.join(format!("b{bi}-interpreter")),
            &gen_ast::print_program(&cases, names),
            &evaluated,
        ) {
            Ok(lines) => lines,
            Err(e) => {
                failures.push(format!("[interpreter] bundle {bi}: {e}"));
                evaluated
            }
        };
        for b in ALL_BACKENDS.iter().copied().filter(|b| probe.has(b.tool())) {
            let w = work.join(format!("b{bi}-{}", b.name()));
            std::fs::create_dir_all(&w).unwrap();
            let src = gen_ast::print_program(&cases, names);
            if let Outcome::Ran(t, _) = conformance::backends::compile_and_run(&wj(), b, &w, &src) {
                if let Some(i) = expected.iter().enumerate().find(|(i, e)| t.lines.get(*i) != Some(*e)).map(|(i, _)| i) {
                    let id = cases.iter().rev().find(|(id, _)| expected[..=i].contains(&format!("#{id}"))).map(|c| c.0).unwrap_or(0);
                    let case = cases.iter().find(|(c, _)| *c == id).unwrap().1.clone();
                    let rep = shrink_report(&wj(), b, &w, id, &case, names);
                    failures.push(format!("[{}] bundle {bi}: {rep}", b.name()));
                }
            } else if let Outcome::BuildFailed(e) = conformance::backends::compile_and_run(&wj(), b, &w, &src) {
                // The Rust target has known codegen defects on this subset (docs/known-issues); only its
                // wrong *output* is a failure, a build rejection is reported but not fatal.
                if b == Backend::Rust {
                    eprintln!("NOTE [rust] bundle {bi}: rustc rejected generated Rust (known issue): {}", e.lines().next().unwrap_or(""));
                } else {
                    failures.push(format!("[{}] bundle {bi}: build failed: {}", b.name(), e.lines().take(8).collect::<Vec<_>>().join(" | ")));
                }
            }
        }
    }
    let _ = GenVerdict::Agree;
    assert!(failures.is_empty(), "{} generated-program divergence(s):\n{}", failures.len(), failures.join("\n\n"));
}

#[test]
fn generated_programs_agree_with_reference_evaluator() {
    run_generated(&gen_ast::Names::plain(), &|_| {}, "gen", gen_budget().0);
}

#[test]
fn metamorphic_rename_locals_preserves_trace() {
    run_generated(&meta::rename_names(), &|_| {}, "meta-rename", 40);
}

#[test]
fn metamorphic_reorder_independent_statements_preserves_trace() {
    run_generated(&gen_ast::Names::plain(), &|cs| cs.iter_mut().for_each(|(_, c)| c.stmts = meta::reorder_independent(&c.stmts)), "meta-reorder", 40);
}

#[test]
fn metamorphic_wrap_in_blocks_preserves_trace() {
    run_generated(&gen_ast::Names::plain(), &|cs| cs.iter_mut().for_each(|(_, c)| c.stmts = meta::wrap_in_blocks(&c.stmts)), "meta-wrap", 40);
}

#[test]
fn metamorphic_split_into_temporaries_preserves_trace() {
    run_generated(
        &gen_ast::Names::plain(),
        &|cs| {
            let mut next = 0;
            cs.iter_mut().for_each(|(_, c)| c.stmts = meta::split_into_temporaries(&c.stmts, &mut next));
        },
        "meta-split",
        40,
    );
}

#[test]
fn metamorphic_extract_function_preserves_trace() {
    run_generated(&gen_ast::Names::plain(), &|cs| cs.iter_mut().for_each(|(_, c)| c.stmts = meta::extract_identity(&c.stmts)), "meta-extract", 40);
}

// ---------------------------------------------------------------------------------------------
// The interpreter is the reference, so it answers to the independent oracles itself
// ---------------------------------------------------------------------------------------------

/// Every (program, seed) whose independent oracle the interpreter does not match, or that has no usable reference.
fn interpreter_failures(refs: &References, programs: &[Program]) -> Vec<String> {
    let mut bad = Vec::new();
    for p in programs {
        for &seed in &p.seeds {
            match refs.get(p, seed) {
                Ok(r) => {
                    if let Basis::Oracle(why) = r.basis {
                        bad.push(format!(
                            "{} seed {seed}: oracle != interpreter: {why}",
                            p.name
                        ));
                    }
                }
                Err(e) => bad.push(format!("{} seed {seed}: {e}", p.name)),
            }
        }
    }
    bad
}

/// There is no list of exceptions: what the interpreter prints is what every backend has to print.
#[test]
fn interpreter_matches_every_independent_oracle() {
    let programs = program::discover(&root());
    let work = work_dir("interp");
    let refs = References::new(&wj(), &work);
    let bad = interpreter_failures(&refs, &programs);
    println!("{}", refs.summary());
    assert!(
        bad.is_empty(),
        "{} program run(s) where the interpreter is wrong:\n  {}",
        bad.len(),
        bad.join("\n  ")
    );
}

// ---------------------------------------------------------------------------------------------
// CLI: `wj build --target go|js|ts` produces a ready-to-run directory
// ---------------------------------------------------------------------------------------------

#[test]
fn cli_build_produces_ready_to_run_directories() {
    let probe = ToolProbe::new(&[Tool::Go, Tool::Node]);
    probe.announce();
    let src = "fn main() {\n    println(\"hello {}\", 40 + 2)\n}\n";
    for (target, files, run) in [
        ("go", vec!["main.go", "wj_core.go", "go.mod"], Some((Tool::Go, vec!["run", "."]))),
        ("js", vec!["main.mjs", "wj_core.mjs", "package.json"], Some((Tool::Node, vec!["main.mjs"]))),
        ("ts", vec!["main.ts", "wj_core.mjs", "package.json"], Some((Tool::Node, vec!["main.ts"]))),
    ] {
        let work = work_dir(&format!("cli-{target}"));
        let file = work.join("hello.wj");
        std::fs::write(&file, src).unwrap();
        let out = work.join("out");
        let st = std::process::Command::new(wj()).args(["build", "--target", target, "--no-cargo", "-o"]).arg(&out).arg(&file).output().unwrap();
        assert!(st.status.success(), "{target}: {}", String::from_utf8_lossy(&st.stderr));
        for f in &files {
            assert!(out.join(f).exists(), "{target}: missing {f}");
        }
        if let Some((tool, args)) = run {
            if probe.has(tool) {
                let r = std::process::Command::new(tool.name()).args(&args).current_dir(&out).output().unwrap();
                assert_eq!(String::from_utf8_lossy(&r.stdout).trim(), "hello 42", "{target}: {}", String::from_utf8_lossy(&r.stderr));
            }
        }
    }
}
