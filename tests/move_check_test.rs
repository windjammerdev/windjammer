//! `wj check` refuses a value that is read after it was moved (WJ0007), at the move, before either engine runs it.
//!
//! The programs of `tests/move_prediction` mark each wrong move with `// WJ0007` at the end of its line; rustc rejects
//! exactly those (E0382), and builds the ones under `accepted/`.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// `wj <args>` on one program of `tests/move_prediction`, with a cache root of its own.
fn wj(args: &[&str], file: &Path) -> Output {
    let cache = tempfile::tempdir().unwrap();
    Command::new(env!("CARGO_BIN_EXE_wj"))
        .args(args)
        .arg(file)
        .current_dir(file.parent().unwrap())
        .env("WJ_CARGO_TARGET_ROOT", cache.path())
        .env("WJ_NO_STALE_WARN", "1")
        .env_remove("WJ_ERROR_FORMAT")
        .output()
        .unwrap()
}

fn text(out: &Output) -> String {
    [&out.stdout, &out.stderr]
        .map(|s| String::from_utf8_lossy(s))
        .concat()
}

fn program(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/move_prediction")
        .join(name)
}

/// The lines `wj check` reports WJ0007 at, in order; any other error fails the test.
fn refused_lines(name: &str) -> Vec<usize> {
    let file = program(name);
    let out = wj(&["check"], &file);
    let said = text(&out);
    let mut lines = Vec::new();
    let mut all = said.lines();
    while let Some(l) = all.next() {
        if l.starts_with("error") {
            assert!(l.starts_with("error[WJ0007]"), "{name}: {said}");
            let at = all
                .next()
                .unwrap_or("")
                .rsplit(':')
                .nth(1)
                .and_then(|n| n.parse().ok());
            lines.push(at.unwrap_or_else(|| panic!("{name}: a move without a place: {said}")));
        }
    }
    assert_eq!(out.status.success(), lines.is_empty(), "{name}: {said}");
    lines.sort_unstable();
    lines
}

fn marked_lines(name: &str) -> Vec<usize> {
    let src = std::fs::read_to_string(program(name)).unwrap();
    src.lines()
        .enumerate()
        .filter(|(_, l)| l.ends_with("// WJ0007"))
        .map(|(i, _)| i + 1)
        .collect()
}

fn refuses_the_marked_moves(name: &str, at_least: usize) {
    let marked = marked_lines(name);
    assert!(marked.len() >= at_least, "{name}: {} marks", marked.len());
    assert_eq!(refused_lines(name), marked, "{name}");
}

/// The interpreter copied `shared` and ran the program; the compiled build stopped at the move (E0382).
#[test]
fn a_value_moved_into_the_loop_list_of_an_inner_loop_is_refused_before_it_runs() {
    let name = "loop_list_in_loop.wj";
    assert_eq!(marked_lines(name).len(), 1);
    refuses_the_marked_moves(name, 1);
    let file = program(name);
    let out = wj(&["run", "--interpret"], &file);
    let said = text(&out);
    assert!(
        !out.status.success() && said.contains("WJ0007") && said.contains("`shared`"),
        "{said}"
    );
    assert!(out.stdout.is_empty(), "the program ran: {said}");
}

#[test]
fn elements_of_a_loop_list_that_are_read_again_are_refused() {
    refuses_the_marked_moves("loop_list_then_read.wj", 3);
}

#[test]
fn values_that_cannot_be_copied_are_refused_after_any_use_that_takes_them() {
    refuses_the_marked_moves("elements_non_clone.wj", 12);
}

#[test]
fn every_path_from_a_move_to_a_read_is_refused() {
    refuses_the_marked_moves("paths_non_clone.wj", 10);
}

/// Each function moves a value on one path and reads it on another, or gives it a new value in between. The programs run
/// interpreted; their compiled output was compared when they were written, and the drift corpus runs both engines on them.
#[test]
fn a_move_that_no_read_follows_is_accepted() {
    for (name, want) in [
        (
            "accepted/paths_without_a_read.wj",
            "1 1\n3 1\n3 4 6\n1 3 4 21\n",
        ),
        ("accepted/stops_and_shadowed_names.wj", "1 1 8\n"),
        ("accepted/loop_list_elements.wj", "35 2 5\n"),
    ] {
        assert_eq!(refused_lines(name), Vec::<usize>::new(), "{name}");
        let file = program(name);
        let out = wj(&["run", "--interpret"], &file);
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            want,
            "{name}: {}",
            text(&out)
        );
    }
}
