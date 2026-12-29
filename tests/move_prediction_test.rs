//! Uses after a move, decided from the IR (`ir::use_after_move`, WJ0007 before either engine runs a program), against
//! the oracle that reads them from the generated Rust (`check::moves`; kept for one release).
//!
//! - The IR verdict refuses at least every move the oracle refuses, at the same line and variable.
//! - Precision gate: across the repository's single-file corpora, every refusal must be a program rustc rejects with
//!   E0382; the list of refused files is pinned here and each entry was checked against the compiled build. A new one
//!   fails until it is confirmed and added (or fixed).

#[path = "common/rel_key.rs"]
mod rel_key;
use rel_key::rel_key;
#[path = "common/scratch.rs"]
mod scratch;
use scratch::Scratch;
use std::path::{Path, PathBuf};
use windjammer::check::moves::{predicted_moves, refused_moves};
use windjammer::diagnostics::Diagnostic;

/// The checker's verdict and the oracle's: both must hold for the shapes the oracle can read.
const VERDICTS: [fn(&Path) -> Vec<Diagnostic>; 2] = [refused_moves, predicted_moves];

/// Line and variable of each refused move.
fn places(d: &[Diagnostic]) -> Vec<(usize, String)> {
    d.iter()
        .map(|d| {
            (
                d.primary_span.as_ref().map_or(0, |s| s.line_start),
                d.message.split('`').nth(1).unwrap_or("").to_string(),
            )
        })
        .collect()
}

fn wj_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            wj_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "wj") {
            out.push(p);
        }
    }
}

/// Every WJ0007 shape points at the move: a primary span on the line that consumes the value, and, for a
/// move inside a loop, a secondary span on the loop header.
#[test]
fn every_predicted_move_has_a_span_and_loop_moves_name_the_loop() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/move_prediction");
    let mut files = Vec::new();
    wj_files(&root, &mut files);
    files.retain(|f| !f.to_string_lossy().contains("/accepted/"));
    files.sort();
    let mut n = 0;
    for f in &files {
        let src = std::fs::read_to_string(f).unwrap();
        for d in refused_moves(f) {
            n += 1;
            let s = d.primary_span.as_ref().unwrap_or_else(|| panic!("{}: no span: {}", f.display(), d.message));
            let line = src.lines().nth(s.line_start - 1).unwrap_or("");
            let var = d.message.split('`').nth(1).unwrap_or("");
            assert!(line.contains(var), "{}: span line {} does not mention `{var}`: {line}", f.display(), s.line_start);
            // a `let` move (alias or field) points at that `let`, not at a read of the same text elsewhere
            if let Some(l) = d.message.split('`').find(|p| p.starts_with("let ")) {
                let head = l.split(" =").next().unwrap_or(l);
                let above = src.lines().take(s.line_start).collect::<Vec<_>>().join(" ");
                assert!(
                    above.contains(head),
                    "{}: span line {} is not in `{head}`: {line}",
                    f.display(),
                    s.line_start
                );
            }
            if d.message.contains("every iteration of the loop") {
                let l = d.secondary_spans.first().unwrap_or_else(|| panic!("{}: loop move without the loop: {}", f.display(), d.message));
                let header = src.lines().nth(l.line_start - 1).unwrap_or("").trim_start();
                assert!(["for ", "while ", "loop"].iter().any(|k| header.starts_with(k)), "{}: {header}", f.display());
            }
        }
    }
    assert!(n >= 30, "only {n} refusals");
}

/// Values that cannot be copied (they hold a channel end) are the moves WJ0007 still reports, one per
/// kind: an owned receiver, an owning argument, a `let` alias, a move inside a loop, a partial move.
#[test]
fn moves_of_values_that_cannot_be_copied_are_reported_per_kind() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/move_prediction");
    let cases = [
        ("receiver_non_clone.wj", "`inbox` is used after `inbox.with_seen()` consumed it: `Inbox::with_seen` takes ownership of its receiver"),
        ("argument_non_clone.wj", "`inbox` is used after the call to `drain` consumed it (its parameter takes ownership)"),
        ("let_alias_non_clone.wj", "`inbox` is used after `let other = inbox` consumed it"),
        ("loop_non_clone.wj", "`inbox` is moved by the call to `drain` in every iteration of the loop"),
        ("loop_if_arm_non_clone.wj", "`inbox` is moved by `let arm = inbox` in every iteration of the loop"),
        ("partial_non_clone.wj", "its field `chan` is gone"),
    ];
    for (f, want) in cases {
        for verdict in VERDICTS {
            let d = verdict(&root.join(f));
            assert_eq!(d.len(), 1, "{f}: {d:?}");
            assert_eq!(d[0].code, "WJ0007", "{f}");
            assert!(d[0].message.contains(want), "{f}: {}", d[0].message);
            let help = d[0].help.join(" ");
            assert!(
                !help.contains(".clone()"),
                "{f}: a copy is impossible, the help must not offer one: {help}"
            );
        }
    }
}

/// The compiler clones where a moved value is used again; those programs build and nothing is reported.
#[test]
fn moves_the_compiler_turns_into_clones_are_not_reported() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/move_prediction/accepted");
    // C6: the moves WJ0007 used to predict (receiver by value, owning argument, inside a loop) are
    // now copies the compiler decides from liveness, so these programs build and nothing is reported.
    for f in [
        "let_copy_auto_cloned.wj",
        "field_auto_cloned.wj",
        "arg_move_reuse.wj",
        "arg_move_in_loop.wj",
        "self_by_value_reuse.wj",
    ] {
        for verdict in VERDICTS {
            let d = verdict(&root.join(f));
            assert!(d.is_empty(), "{f}: {d:?}");
        }
    }
}

/// A value without `Clone` (a struct holding a trait object or a channel end) is never copied: reading it
/// again after a move is reported as WJ0007.
#[test]
fn moved_values_without_clone_are_still_reported() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/move_prediction/rejected");
    for verdict in VERDICTS {
        let d = verdict(&root.join("box_dyn_holder_reuse.wj"));
        assert_eq!(d.len(), 1, "{d:?}");
        assert_eq!(d[0].code, "WJ0007");
        assert!(d[0].message.contains("`h`"), "{}", d[0].message);
    }
}

/// See `the_oracle_refuses_moves_that_rustc_accepts`.
const ORACLE_FALSE_REFUSALS: &str = "tests/move_prediction/accepted/stops_and_shadowed_names.wj";

/// The oracle finds a name in the generated text by its spelling and does not know a call that stops the program: it
/// refuses three moves here that rustc accepts. Once it does not, the comparison below needs no exception.
#[test]
fn the_oracle_refuses_moves_that_rustc_accepts() {
    let f = Path::new(env!("CARGO_MANIFEST_DIR")).join(ORACLE_FALSE_REFUSALS);
    assert_eq!(places(&refused_moves(&f)), vec![]);
    assert_eq!(predicted_moves(&f).len(), 3);
}

#[test]
fn refusals_across_the_corpora_include_the_oracles() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    for d in ["examples", "tests"] {
        wj_files(&root.join(d), &mut files);
    }
    files.sort();
    // The drift corpus is a copy of whole multi-file projects (their types live in sibling files): one file of it read
    // alone cannot be judged, and the drift corpus has its own compiled baseline.
    files.retain(|f| !f.starts_with(root.join("tests/drift_corpus")));
    let (mut hits, mut lost, mut oracle) = (Vec::new(), Vec::new(), 0);
    for f in &files {
        let d = refused_moves(f);
        let refused = places(&d);
        let key = rel_key(f.strip_prefix(root).unwrap_or(f));
        if !d.is_empty() {
            hits.push(format!("{key} {}", d.len()));
        }
        for place in places(&predicted_moves(f)) {
            oracle += 1;
            // the oracle finds the line by searching the text; where that fails it has none
            let known = refused
                .iter()
                .any(|r| r.1 == place.1 && (place.0 == 0 || r.0 == place.0));
            if !known && key != ORACLE_FALSE_REFUSALS {
                lost.push(format!("{key}:{} `{}`", place.0, place.1));
            }
        }
    }
    assert!(
        oracle >= 7,
        "the oracle refused only {oracle} moves: it compares nothing"
    );
    assert!(
        lost.is_empty(),
        "the oracle refuses moves the IR accepts: {lost:#?}"
    );
    // Each confirmed with rustc on the generated code (E0382). The compiler copies a moved value that is read again, so
    // only values that cannot be copied, and elements of the list in a `for` header, are refused.
    let expected: &[&str] = &[
        "tests/move_prediction/argument_non_clone.wj 1",
        "tests/move_prediction/elements_non_clone.wj 12",
        "tests/move_prediction/let_alias_non_clone.wj 1",
        "tests/move_prediction/loop_if_arm_non_clone.wj 1",
        "tests/move_prediction/loop_list_in_loop.wj 1",
        "tests/move_prediction/loop_list_then_read.wj 3",
        "tests/move_prediction/loop_non_clone.wj 1",
        "tests/move_prediction/partial_non_clone.wj 1",
        "tests/move_prediction/paths_non_clone.wj 10",
        "tests/move_prediction/receiver_non_clone.wj 1",
        "tests/move_prediction/rejected/box_dyn_holder_reuse.wj 1",
    ];
    assert_eq!(hits, expected, "{} files scanned", files.len());
}

/// Real agent programs: the Windjammer drafts of agent pilot 4 (first and final source of every trial). A
/// prediction on one must be confirmed against the compiled build and pinned here.
#[test]
fn predictions_on_agent_drafts() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut trials = Vec::new();
    wj_json(&root.join("bench/agent-dx/results/pilot4/trials"), &mut trials);
    trials.sort();
    let _scr = Scratch::new("move-drafts");
    let dir = _scr.path().to_path_buf();
    std::fs::create_dir_all(&dir).unwrap();
    let mut hits = Vec::new();
    let mut n = 0;
    for t in &trials {
        let doc: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(t).unwrap()).unwrap();
        if doc["lang"] != "wj" {
            continue;
        }
        for key in ["first_source", "final_source"] {
            let Some(src) = doc[key].as_str().filter(|s| !s.is_empty()) else { continue };
            let f = dir.join("main.wj");
            std::fs::write(&f, src).unwrap();
            n += 1;
            if VERDICTS.iter().any(|verdict| !verdict(&f).is_empty()) {
                hits.push(format!(
                    "{} {key}",
                    t.file_name().unwrap().to_string_lossy()
                ));
            }
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    let expected: &[&str] = &[];
    assert!(n > 100, "only {n} drafts");
    assert_eq!(hits, expected, "{n} drafts scanned");
}

fn wj_json(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        if e.path().extension().is_some_and(|x| x == "json") {
            out.push(e.path());
        }
    }
}
