//! Ratchets are inequalities (docs/design/generated-files-out-of-git.md, step 3).
//!
//! * The base guard: with `WJ_RATCHET_BASE=<merge-base sha>` (scripts/lib/ratchet-base.sh) no ceiling row may rise
//!   above its value at the merge-base without a new `# ratchet-raise <value>: <reason>` marker above it. This also
//!   proves a `scripts/ratchet-tighten.sh` PR only lowers values (`ratchet_diff_only_lowers`).
//! * The format gate: ceiling rows are separated by a blank line, so two PRs editing neighboring rows merge cleanly;
//!   a ceiling folder (`*.d`) holds one fragment per row instead.
//! * Must-fail fixtures: a raised ceiling, reused slack, a grown function and a conflicting merge each go red.

#[path = "common/arch_scan.rs"]
mod arch_scan;
#[path = "common/ratchet.rs"]
mod ratchet;
#[path = "common/scratch.rs"]
mod scratch;

use ratchet::{ceiling_raises, parse_rows, raise_allowed, slack_reuse, Counts, Format};
use std::path::Path;
use std::process::Command;

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

// ---------------------------------------------------------------------------------------------
// The real gates
// ---------------------------------------------------------------------------------------------

/// `ratchet_diff_only_lowers`: against the merge-base no ceiling row rises (a new non-zero row counts as a rise)
/// unless this PR adds an explicit raise marker above it.
#[test]
fn ratchet_diff_only_lowers() {
    let Some(base) = ratchet::base_commit(root()) else {
        return ratchet::note_no_base("ceiling files");
    };
    let v = ratchet::guard_files(root(), &base);
    assert!(
        v.is_empty(),
        "a ceiling was raised above the merge-base {}. Fix the code instead, or raise the row on purpose with \
         `# ratchet-raise <value>: <reason>` directly above it:\n{}",
        &base[..base.len().min(12)],
        v.join("\n")
    );
}

/// Rows are separated by a blank line: two consecutive row lines would conflict when neighbors are edited.
fn adjacent_rows(text: &str, format: Format) -> Vec<String> {
    let is_row = |l: &str| match format {
        Format::Toml => l.starts_with('"'),
        Format::Tsv | Format::Set => !l.is_empty() && !l.starts_with('#'),
    };
    let lines: Vec<&str> = text.lines().map(str::trim).collect();
    lines
        .windows(2)
        .filter(|w| is_row(w[0]) && is_row(w[1]))
        .map(|w| format!("  `{}` is directly followed by `{}`", w[0], w[1]))
        .collect()
}

#[test]
fn ceiling_files_separate_rows_with_a_blank_line() {
    let mut bad = Vec::new();
    for (rel, format) in ratchet::CEILING_FILES {
        if root().join(rel).is_dir() {
            continue;
        }
        let text = std::fs::read_to_string(root().join(rel)).unwrap_or_default();
        bad.extend(adjacent_rows(&text, *format).into_iter().map(|l| format!("{rel}:{l}")));
    }
    assert!(bad.is_empty(), "ceiling rows need a blank line between them (neighboring edits then merge cleanly):\n{}", bad.join("\n"));
}

fn changelog_gate(repo: &Path, base: &str) -> std::process::Output {
    Command::new("bash")
        .arg(root().join("scripts/ci/check_changelog_direct_edit.sh"))
        .arg(base)
        .current_dir(repo)
        .output()
        .expect("run scripts/ci/check_changelog_direct_edit.sh")
}

/// A pull request never edits CHANGELOG.md; it adds a changelog.d fragment (changelog.d/README.md).
#[test]
fn branch_does_not_edit_changelog_directly() {
    let Some(base) = ratchet::base_commit(root()) else {
        ratchet::note_no_base("changelog direct-edit gate");
        return;
    };
    let out = changelog_gate(root(), &base);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stdout));
}

#[test]
fn must_fail_editing_the_changelog_directly() {
    let dir = scratch::Scratch::new("changelog-gate");
    let git = |args: &[&str]| {
        let o = Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "core.hooksPath=/dev/null", "-c", "commit.gpgsign=false"])
            .args(args)
            .current_dir(&dir)
            .output()
            .unwrap();
        assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
    };
    let append = |text: &str| {
        let old = std::fs::read_to_string(dir.join("CHANGELOG.md")).unwrap();
        std::fs::write(dir.join("CHANGELOG.md"), old + text).unwrap();
    };
    git(&["init", "-q", "-b", "main"]);
    std::fs::create_dir_all(dir.join("changelog.d")).unwrap();
    std::fs::write(dir.join("CHANGELOG.md"), "# Changelog\n\n## [Unreleased]\n").unwrap();
    std::fs::write(dir.join("changelog.d/old.md"), "### Fixed\n- old\n").unwrap();
    git(&["add", "-A"]);
    git(&["commit", "-qm", "base"]);
    let base = String::from_utf8(Command::new("git").args(["rev-parse", "HEAD"]).current_dir(&dir).output().unwrap().stdout).unwrap();
    let base = base.trim();
    // the gate script runs from its own checkout root, so give the scratch repo an untracked copy
    // Keep it out of every commit: a tracked copy is deleted by `git checkout` of a base that lacks it (bash then exits 127).
    std::fs::write(dir.join(".git/info/exclude"), "/scripts/\n").unwrap();
    std::fs::create_dir_all(dir.join("scripts/ci")).unwrap();
    std::fs::copy(root().join("scripts/ci/check_changelog_direct_edit.sh"), dir.join("scripts/ci/check_changelog_direct_edit.sh")).unwrap();
    let code = || changelog_gate_at(&dir, base).status.code();
    // a fragment alone is fine
    std::fs::write(dir.join("changelog.d/new.md"), "### Fixed\n- new\n").unwrap();
    git(&["add", "-A"]);
    git(&["commit", "-qm", "fragment"]);
    assert_eq!(code(), Some(0), "a fragment-only branch must pass");
    // a direct edit goes red
    append("\n- direct\n");
    git(&["commit", "-qam", "direct edit"]);
    assert_eq!(code(), Some(1), "a direct CHANGELOG.md edit must fail the gate");
    // a release fold (the deleted fragment's bullet moves into CHANGELOG.md) is allowed
    git(&["checkout", "-q", "-b", "fold", base]);
    git(&["rm", "-q", "changelog.d/old.md"]);
    append("\n### Fixed\n- old\n");
    git(&["commit", "-qam", "fold"]);
    assert_eq!(code(), Some(0), "a fold that moves deleted fragments' bullets into CHANGELOG.md must pass");
    // injection: deleting any fragment does not license any CHANGELOG.md edit
    git(&["checkout", "-q", "-b", "inject", base]);
    git(&["rm", "-q", "changelog.d/old.md"]);
    append("- injected\n");
    git(&["commit", "-qam", "inject"]);
    assert_eq!(code(), Some(1), "a bullet that no deleted fragment holds must fail the gate");
    // a fold may not use a fragment's bullet twice, add prose, or remove a line
    for (branch, from, edit) in [
        ("twice", base, "\n### Fixed\n- old\n- old\n"),
        ("prose", base, "\n### Fixed\n- old\nprose\n"),
    ] {
        git(&["checkout", "-q", "-b", branch, from]);
        git(&["rm", "-q", "changelog.d/old.md"]);
        append(edit);
        git(&["commit", "-qam", branch]);
        assert_eq!(code(), Some(1), "{branch}: must fail the gate");
    }
    git(&["checkout", "-q", "-b", "removed", "fold"]);
    let text = std::fs::read_to_string(dir.join("CHANGELOG.md")).unwrap();
    std::fs::write(dir.join("CHANGELOG.md"), text.replacen("# Changelog\n", "", 1)).unwrap();
    git(&["commit", "-qam", "removed"]);
    assert_eq!(code(), Some(1), "a fold that removes a CHANGELOG.md line must fail the gate");
}

fn changelog_gate_at(repo: &Path, base: &str) -> std::process::Output {
    let script = repo.join("scripts/ci/check_changelog_direct_edit.sh");
    assert!(script.is_file(), "the gate script copy vanished from the scratch repo (a checkout deleted it?): {}", script.display());
    Command::new("bash").arg(script).arg(base).current_dir(repo).output().unwrap()
}

/// `<section>."<key>" = N` (N in canonical decimal) or `<section>."<key>" = "text"`: `(section, key)`, else `None`.
fn canonical_row(row: &str) -> Option<(&str, &str)> {
    let (section, rest) = row.split_once(".\"")?;
    let (key, value) = rest.split_once("\" = ")?;
    let ident = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    let plain = |s: &str| !s.contains('"') && !s.contains('\\');
    let number = !value.is_empty() && value.chars().all(|c| c.is_ascii_digit()) && (value == "0" || !value.starts_with('0'));
    let text = value.len() >= 2 && value.starts_with('"') && value.ends_with('"') && plain(&value[1..value.len() - 1]);
    (ident(section) && !key.is_empty() && plain(key) && (number || text)).then_some((section, key))
}

/// The one form of a fragment in a TOML ceiling folder: an optional `# ratchet-raise N: reason` line, then exactly
/// one canonical row, then nothing; its path under the folder (`rel`, `/`-separated) is `<section>/<key>.toml`.
/// `None` when `text` has that form, else what is wrong.
fn fragment_form_error(rel: &str, text: &str) -> Option<String> {
    let Some(body) = text.strip_suffix('\n') else {
        return Some("does not end with one newline".to_string());
    };
    let lines: Vec<&str> = body.split('\n').collect();
    let (marker, row) = match lines.as_slice() {
        [row] => (None, *row),
        [marker, row] => (Some(*marker), *row),
        _ => return Some(format!("has {} lines; a fragment is one row, under at most one raise marker", lines.len())),
    };
    if let Some(m) = marker {
        let ok = m.strip_prefix(ratchet::RAISE_MARKER).and_then(|r| r.split_once(": ")).is_some_and(|(n, why)| {
            !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()) && !why.trim().is_empty()
        });
        if !ok {
            return Some(format!("`{m}` is not a `{}N: reason` marker", ratchet::RAISE_MARKER));
        }
    }
    let Some((section, key)) = canonical_row(row) else {
        return Some(format!("`{row}` is not one canonical row `<section>.\"<key>\" = N` (or `= \"text\"`)"));
    };
    let want = format!("{section}/{key}.toml");
    (rel != want).then(|| format!("holds the row for `{want}`"))
}

#[test]
fn ceiling_folders_hold_one_row_per_fragment() {
    let mut bad = Vec::new();
    for (rel, format) in ratchet::CEILING_FILES {
        let dir = root().join(rel);
        if !dir.is_dir() {
            continue;
        }
        let mut stack = vec![dir.clone()];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                    continue;
                }
                if p.file_name().is_some_and(|n| n == "README.md") {
                    continue;
                }
                let inner: Vec<String> = p
                    .strip_prefix(&dir)
                    .unwrap()
                    .components()
                    .map(|c| c.as_os_str().to_string_lossy().into_owned())
                    .collect();
                let text = std::fs::read_to_string(&p).unwrap_or_default();
                let error = match format {
                    Format::Toml => fragment_form_error(&inner.join("/"), &text),
                    Format::Tsv | Format::Set => {
                        let rows = parse_rows(&text, *format).len();
                        (rows != 1).then(|| format!("has {rows} rows"))
                    }
                };
                if let Some(e) = error {
                    bad.push(format!("{rel}/{}: {e}", inner.join("/")));
                }
            }
        }
    }
    assert!(
        bad.is_empty(),
        "a ceiling folder holds exactly one canonical row per fragment, at the path its key names (so PRs on different \
         entries never conflict):\n{}",
        bad.join("\n")
    );
}

#[test]
fn must_fail_a_fragment_that_is_not_one_canonical_row() {
    let ok = [
        ("conventions/Ok.toml", "conventions.\"Ok\" = \"docs/spec/errors.md\"\n"),
        ("name_matches/src/a.rs.toml", "name_matches.\"src/a.rs\" = 3\n"),
        ("name_matches/src/a.rs.toml", "name_matches.\"src/a.rs\" = 0\n"),
        ("name_matches/src/a.rs.toml", "# ratchet-raise 7: split\nname_matches.\"src/a.rs\" = 7\n"),
    ];
    for (rel, text) in ok {
        assert_eq!(fragment_form_error(rel, text), None, "{rel}: {text:?}");
    }
    let bad = [
        ("two rows", "name_matches.\"src/a.rs\" = 3\nname_matches.\"src/b.rs\" = 3\n"),
        ("trailing comment", "name_matches.\"src/a.rs\" = 3 # note\n"),
        ("hex value", "name_matches.\"src/a.rs\" = 0x63\n"),
        ("underscore value", "name_matches.\"src/a.rs\" = 1_00\n"),
        ("leading zero", "name_matches.\"src/a.rs\" = 07\n"),
        ("literal key", "name_matches.'src/a.rs' = 3\n"),
        ("section header", "[name_matches]\n\"src/a.rs\" = 3\n"),
        ("no final newline", "name_matches.\"src/a.rs\" = 3"),
        ("blank line after", "name_matches.\"src/a.rs\" = 3\n\n"),
        ("marker below the row", "name_matches.\"src/a.rs\" = 3\n# ratchet-raise 3: x\n"),
        ("blank under the marker", "# ratchet-raise 3: x\n\nname_matches.\"src/a.rs\" = 3\n"),
        ("other comment", "# note\nname_matches.\"src/a.rs\" = 3\n"),
        ("marker without reason", "# ratchet-raise 3:\nname_matches.\"src/a.rs\" = 3\n"),
        ("other key", "name_matches.\"src/b.rs\" = 3\n"),
        ("other section", "fallback_legacy.\"src/a.rs\" = 3\n"),
        ("empty", ""),
    ];
    for (what, text) in bad {
        assert!(fragment_form_error("name_matches/src/a.rs.toml", text).is_some(), "{what} must be refused: {text:?}");
    }
}

#[test]
fn every_ceiling_file_exists_and_has_rows_or_is_empty_on_purpose() {
    for (rel, _) in ratchet::CEILING_FILES {
        assert!(root().join(rel).exists(), "{rel} is listed in tests/common/ratchet.rs CEILING_FILES but missing");
    }
}

// ---------------------------------------------------------------------------------------------
// Must-fail fixtures
// ---------------------------------------------------------------------------------------------

const BASE: &str = "[long_functions]\n\n\"src/a.rs::f\" = 310\n\n\"src/b.rs::g\" = 305\n";

#[test]
fn must_fail_raising_a_ceiling_without_the_allow_marker() {
    let raised = BASE.replace("= 310", "= 311");
    let v = ceiling_raises("t", BASE, &raised, Format::Toml);
    assert_eq!(v.len(), 1, "{v:?}");
    assert!(v[0].contains("src/a.rs::f"), "{v:?}");
    // a brand-new non-zero row is a raise too
    let added = format!("{BASE}\n\"src/c.rs::h\" = 301\n");
    assert_eq!(ceiling_raises("t", BASE, &added, Format::Toml).len(), 1);
    // lowering, zeroing and removing rows are fine
    let lowered = BASE.replace("= 310", "= 305").replace("\n\"src/b.rs::g\" = 305\n", "\n\"src/b.rs::g\" = 0\n");
    assert!(ceiling_raises("t", BASE, &lowered, Format::Toml).is_empty());
    assert!(ceiling_raises("t", BASE, "[long_functions]\n", Format::Toml).is_empty());
}

#[test]
fn the_allow_marker_must_be_new_and_cover_the_value() {
    let marked = BASE.replace("\"src/a.rs::f\" = 310", "# ratchet-raise 320: split lands next week\n\"src/a.rs::f\" = 315");
    assert!(ceiling_raises("t", BASE, &marked, Format::Toml).is_empty(), "a new marker covering the value allows the raise");
    let too_high = marked.replace("= 315", "= 321");
    assert_eq!(ceiling_raises("t", BASE, &too_high, Format::Toml).len(), 1, "a marker only covers up to its value");
    // the marker already exists at the base: it cannot be reused for a second raise
    let again = marked.replace("= 315", "= 318");
    assert_eq!(ceiling_raises("t", &marked, &again, Format::Toml).len(), 1, "an old marker is spent");
    assert_eq!(raise_allowed(BASE, &marked, Format::Toml, None).get("src/a.rs::f"), Some(&320));
    assert!(raise_allowed(&marked, &marked, Format::Toml, None).is_empty());
}

#[test]
fn must_fail_reusing_slack_against_the_merge_base() {
    // ceiling 10, measured at the base 8 (an earlier improvement left 2 of slack), HEAD measures 9.
    let counts = |n: u64| Counts::from([("src/a.rs".to_string(), n)]);
    let ceiling = counts(10);
    let (base, head) = (counts(8), counts(9));
    assert!(arch_scan::compare(&head, &ceiling).regressions.is_empty(), "the ceiling alone lets it through");
    let v = slack_reuse("t", &head, &base, &Default::default());
    assert_eq!(v.len(), 1, "against the base it is red: {v:?}");
    // equal to the base, or lower, is fine; an explicit marker for the key allows a rise
    assert!(slack_reuse("t", &counts(8), &base, &Default::default()).is_empty());
    assert!(slack_reuse("t", &counts(7), &base, &Default::default()).is_empty());
    let allowed = std::collections::BTreeMap::from([("src/a.rs".to_string(), 9)]);
    assert!(slack_reuse("t", &head, &base, &allowed).is_empty());
    // a new file (absent at the base) with a non-zero count is a rise
    assert_eq!(slack_reuse("t", &counts(1), &Counts::new(), &Default::default()).len(), 1);
}

#[test]
fn must_fail_a_function_grown_past_its_ceiling_but_shrinking_is_only_a_note() {
    let m = |n: u64| Counts::from([("src/a.rs::f".to_string(), n)]);
    let ceiling = m(310);
    assert_eq!(arch_scan::compare(&m(311), &ceiling).regressions.len(), 1, "growth is red");
    let shrunk = arch_scan::compare(&m(300), &ceiling);
    assert!(shrunk.regressions.is_empty(), "shrinking is green");
    assert_eq!(shrunk.stale.len(), 1, "and is reported as can tighten");
    // the real scanner sees one more line in a long function
    let body = |n: usize| format!("fn big() {{\n{}}}\n", "    let x = 1;\n".repeat(n));
    let len = |n: usize| arch_scan::functions(&arch_scan::strip_code(&body(n)))[0].len;
    assert_eq!(len(301) + 1, len(302));
}

#[test]
fn the_format_gate_notices_adjacent_rows() {
    assert!(!adjacent_rows("[s]\n\"a\" = 1\n\"b\" = 2\n", Format::Toml).is_empty());
    assert!(adjacent_rows("[s]\n\n\"a\" = 1\n\n\"b\" = 2\n", Format::Toml).is_empty());
    assert!(!adjacent_rows("a\t1\nb\t2\n", Format::Tsv).is_empty());
    assert!(adjacent_rows("# c\na\t1\n\nb\t2\n", Format::Tsv).is_empty());
}

#[test]
fn rows_parse_in_every_ceiling_format() {
    let toml = "[caps]\n\n\"a=b.rs\" = 3\n\n[dead]\n\n\"x.rs\" = \"reason = text\"\n\n[[allow]]\nfile = \"t.rs\"\n# ratchet-raise 5: why\nmax = 4\n";
    let rows = parse_rows(toml, Format::Toml);
    assert_eq!(rows[&("caps".to_string(), "a=b.rs".to_string())].value, 3);
    assert_eq!(rows[&("dead".to_string(), "x.rs".to_string())].value, 1);
    let t = &rows[&("allow".to_string(), "t.rs".to_string())];
    assert_eq!((t.value, t.raise), (4, Some(5)));
    assert_eq!(parse_rows("# h\np/q.rs\t2\n\nr.rs\t1\n", Format::Tsv).len(), 2);
    assert_eq!(parse_rows("# h\nentry one\n\nentry two\n", Format::Set).len(), 2);
}

// ---------------------------------------------------------------------------------------------
// Merge fixture: neighboring rows edited on two branches merge without a conflict
// ---------------------------------------------------------------------------------------------

fn git(dir: &Path, args: &[&str]) -> (bool, String) {
    let o = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "core.hooksPath=/dev/null", "-c", "commit.gpgsign=false"])
        .args(args)
        .output()
        .expect("git runs");
    (o.status.success(), format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)))
}

/// Lower row `lo` on one branch and row `hi` on another; true when the merge is clean.
fn merges_cleanly(initial: &str, edit_a: (&str, &str), edit_b: (&str, &str)) -> bool {
    let dir = scratch::Scratch::new("ratchet-merge");
    let file = dir.path().join("ceilings.toml");
    assert!(git(dir.path(), &["init", "-q", "-b", "main"]).0);
    std::fs::write(&file, initial).unwrap();
    assert!(git(dir.path(), &["add", "-A"]).0);
    assert!(git(dir.path(), &["commit", "-qm", "base"]).0);
    for (branch, (from, to)) in [("a", edit_a), ("b", edit_b)] {
        assert!(git(dir.path(), &["checkout", "-q", "-b", branch, "main"]).0);
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains(from), "{from} not in file");
        std::fs::write(&file, text.replace(from, to)).unwrap();
        assert!(git(dir.path(), &["commit", "-qam", branch]).0);
    }
    assert!(git(dir.path(), &["checkout", "-q", "a"]).0);
    git(dir.path(), &["merge", "--no-edit", "b"]).0
}

#[test]
fn adjacent_row_edits_from_two_branches_merge_without_conflict() {
    let spaced = "[s]\n\n\"a\" = 10\n\n\"b\" = 20\n\n\"c\" = 30\n\n\"d\" = 40\n";
    assert!(
        merges_cleanly(spaced, ("\"b\" = 20", "\"b\" = 19"), ("\"c\" = 30", "\"c\" = 29")),
        "neighboring rows separated by blank lines must merge cleanly"
    );
    // controls: the same edits on a file without blank lines conflict, and two edits of one row conflict
    let packed = "[s]\n\"a\" = 10\n\"b\" = 20\n\"c\" = 30\n\"d\" = 40\n";
    assert!(
        !merges_cleanly(packed, ("\"b\" = 20", "\"b\" = 19"), ("\"c\" = 30", "\"c\" = 29")),
        "control: without blank lines git conflicts (this is why the format exists)"
    );
    assert!(!merges_cleanly(spaced, ("\"b\" = 20", "\"b\" = 19"), ("\"b\" = 20", "\"b\" = 18")), "the same row still conflicts");
}

#[test]
fn assert_ratchet_names_the_ratchet_and_prints_offenders_but_only_notes_slack() {
    ratchet::assert_ratchet("zero ceiling", 0, 0, || unreachable!("no offenders to print"));
    ratchet::assert_ratchet("slack", 1, 3, || unreachable!());
    let err = std::panic::catch_unwind(|| ratchet::assert_ratchet("G2 round-trip divergences", 1, 0, || "offender-xyz".to_string())).unwrap_err();
    let msg = err.downcast_ref::<String>().cloned().unwrap_or_default();
    assert!(msg.contains("G2 round-trip divergences") && msg.contains("offender-xyz"), "{msg}");
}

// ---------------------------------------------------------------------------------------------
// The base guard needs no environment variable (WJ_RATCHET_BASE unset)
// ---------------------------------------------------------------------------------------------

const GUARDED: &str = "docs/bare-name-lookup-baseline.toml";

/// A scratch repo whose trunk ref `origin/next/v0.50.0` points at a commit with row `"a.rs" = 1`, then one more
/// commit that writes `head_text` over the ceiling file. Returns the trunk commit.
fn repo_with_trunk(dir: &scratch::Scratch, head_text: &str) -> String {
    let file = dir.path().join(GUARDED);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    assert!(git(dir.path(), &["init", "-q", "-b", "main"]).0);
    std::fs::write(&file, "[caps]\n\n\"a.rs\" = 1\n").unwrap();
    assert!(git(dir.path(), &["add", "-A"]).0);
    assert!(git(dir.path(), &["commit", "-qm", "base"]).0);
    let base = git(dir.path(), &["rev-parse", "HEAD"]).1.trim().to_string();
    assert!(git(dir.path(), &["update-ref", "refs/remotes/origin/next/v0.50.0", &base]).0);
    std::fs::write(&file, head_text).unwrap();
    assert!(git(dir.path(), &["commit", "-qam", "head"]).0);
    base
}

/// Must-fail: with the variable unset the base is computed from the trunk ref and an unmarked raise is rejected.
#[test]
fn unmarked_raise_is_rejected_with_the_base_variable_unset() {
    let dir = scratch::Scratch::new("ratchet-unset-base");
    let base = repo_with_trunk(&dir, "[caps]\n\n\"a.rs\" = 2\n");
    let resolved = ratchet::resolve_base(dir.path(), None).expect("base resolves from the trunk ref");
    assert_eq!(resolved.as_deref(), Some(base.as_str()));
    let v = ratchet::guard_files(dir.path(), &base);
    assert!(v.iter().any(|l| l.contains("a.rs") && l.contains("ceiling 2 > base 1")), "raise not caught: {v:?}");
}

/// Control: the same raise with a marker is accepted, so the test above fails for the right reason.
#[test]
fn marked_raise_is_accepted_with_the_base_variable_unset() {
    let dir = scratch::Scratch::new("ratchet-unset-base-ok");
    let base = repo_with_trunk(&dir, "[caps]\n\n# ratchet-raise 2: needed\n\"a.rs\" = 2\n");
    let resolved = ratchet::resolve_base(dir.path(), None).unwrap();
    assert_eq!(resolved.as_deref(), Some(base.as_str()));
    assert!(ratchet::guard_files(dir.path(), &base).is_empty());
}

/// Fail closed: a git checkout with no trunk ref, or a variable naming a missing commit, is an error, not a skip.
/// Without git the guard is skipped (`Ok(None)`).
#[test]
fn base_guard_fails_closed_in_git_and_skips_without_git() {
    let git_dir = scratch::Scratch::new("ratchet-no-trunk");
    assert!(git(git_dir.path(), &["init", "-q", "-b", "main"]).0);
    std::fs::write(git_dir.path().join("f"), "x").unwrap();
    assert!(git(git_dir.path(), &["add", "-A"]).0);
    assert!(git(git_dir.path(), &["commit", "-qm", "c"]).0);
    assert!(ratchet::resolve_base(git_dir.path(), None).is_err(), "no trunk ref must fail closed");
    assert!(ratchet::resolve_base(git_dir.path(), Some("deadbeefdeadbeefdeadbeefdeadbeefdeadbeef")).is_err());
    let plain = scratch::Scratch::new("ratchet-no-git");
    assert_eq!(ratchet::resolve_base(plain.path(), None), Ok(None));
}

#[test]
fn a_pending_raise_marker_does_not_cross_a_section_header() {
    let text = "[a]\n\n# ratchet-raise 5: why\n\n[b]\n\n\"k.rs\" = 5\n";
    let rows = parse_rows(text, Format::Toml);
    let row = rows.get(&("b".to_string(), "k.rs".to_string())).expect("row parsed");
    assert!(row.marker.is_none() && row.raise.is_none(), "marker leaked across the header: {row:?}");
}

// ---------------------------------------------------------------------------------------------
// The base guard on a ceiling folder (`docs/heuristic-allowlist.d`): each fragment is parsed on its own
// ---------------------------------------------------------------------------------------------

const FRAG_A: &str = "docs/heuristic-allowlist.d/name_matches/src/a.rs.toml";
const FRAG_B: &str = "docs/heuristic-allowlist.d/name_matches/src/b.rs.toml";

/// A scratch repo whose base commit holds the `base` files; then each `(path, text)` of `head` is applied to the
/// working tree in order (an empty text deletes the file). Returns the guard's violations against the base.
fn fragment_guard(base: &[(&str, &str)], head: &[(&str, &str)]) -> Vec<String> {
    let dir = scratch::Scratch::new("ratchet-fragments");
    let apply = |files: &[(&str, &str)]| {
        for (rel, text) in files {
            let file = dir.path().join(rel);
            if text.is_empty() {
                std::fs::remove_file(&file).unwrap();
            } else {
                std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                std::fs::write(&file, text).unwrap();
            }
        }
    };
    assert!(git(dir.path(), &["init", "-q", "-b", "main"]).0);
    apply(base);
    assert!(git(dir.path(), &["add", "-A"]).0);
    assert!(git(dir.path(), &["commit", "-qm", "base"]).0);
    let base_sha = git(dir.path(), &["rev-parse", "HEAD"]).1.trim().to_string();
    apply(head);
    ratchet::guard_files(dir.path(), &base_sha)
}

fn names(v: &[String], key: &str, what: &str) -> bool {
    v.iter().any(|l| l.contains(key) && l.contains(what))
}

/// Must-fail: a marker moved below its own row must not raise the next fragment's row. Concatenating the
/// fragments carried A's marker onto B's row, which then counted as a fresh raise of B.
#[test]
fn must_fail_a_raise_marker_leaking_into_the_next_fragment() {
    let base = [
        (FRAG_A, "# ratchet-raise 7: split\nname_matches.\"src/a.rs\" = 7\n"),
        (FRAG_B, "name_matches.\"src/b.rs\" = 3\n"),
    ];
    let head = [
        (FRAG_A, "name_matches.\"src/a.rs\" = 7\n# ratchet-raise 7: split\n"),
        (FRAG_B, "name_matches.\"src/b.rs\" = 7\n"),
    ];
    let v = fragment_guard(&base, &head);
    assert!(names(&v, "src/b.rs", "ceiling 7 > base 3"), "B's unmarked raise must be reported: {v:?}");
    assert!(names(&v, "src/a.rs.toml", "not directly above the row"), "A's stray marker must be reported: {v:?}");
    // control: the same raise of B with a new marker directly above B's own row is accepted
    let marked = [(FRAG_B, "# ratchet-raise 7: needed\nname_matches.\"src/b.rs\" = 7\n")];
    let v = fragment_guard(&base, &marked);
    assert!(v.is_empty(), "a marker in B's own fragment allows B's raise: {v:?}");
}

/// Controls for the folder: every unmarked raise is red.
#[test]
fn must_fail_unmarked_raises_in_a_ceiling_folder() {
    let a3 = [(FRAG_A, "name_matches.\"src/a.rs\" = 3\n")];
    // (a) a fragment's count rises with no marker
    let v = fragment_guard(&a3, &[(FRAG_A, "name_matches.\"src/a.rs\" = 4\n")]);
    assert!(names(&v, "src/a.rs", "ceiling 4 > base 3"), "(a): {v:?}");
    // (b) a new fragment with a non-zero value and no marker
    let v = fragment_guard(&a3, &[(FRAG_B, "name_matches.\"src/b.rs\" = 1\n")]);
    assert!(names(&v, "src/b.rs", "ceiling 1 > base 0"), "(b): {v:?}");
    // (c) a fragment deleted and added again with a higher value, under the marker it already had at the base
    let marked = [(FRAG_A, "# ratchet-raise 7: split\nname_matches.\"src/a.rs\" = 3\n")];
    let readded = [(FRAG_A, ""), (FRAG_A, "# ratchet-raise 7: split\nname_matches.\"src/a.rs\" = 5\n")];
    let v = fragment_guard(&marked, &readded);
    assert!(names(&v, "src/a.rs", "ceiling 5 > base 3"), "(c): {v:?}");
    // (d) a fragment renamed to a new key keeps its non-zero value: a new row
    let c = "docs/heuristic-allowlist.d/name_matches/src/c.rs.toml";
    let v = fragment_guard(&a3, &[(FRAG_A, ""), (c, "name_matches.\"src/c.rs\" = 3\n")]);
    assert!(names(&v, "src/c.rs", "ceiling 3 > base 0"), "(d): {v:?}");
    // (e) the base has only the file the folder replaced; the folder raises one row
    let file = [("docs/heuristic-allowlist.toml", "[name_matches]\n\n\"src/a.rs\" = 3\n")];
    let v = fragment_guard(&file, &a3.map(|(p, _)| (p, "name_matches.\"src/a.rs\" = 4\n")));
    assert!(names(&v, "src/a.rs", "ceiling 4 > base 3"), "(e): {v:?}");
    // controls: no change, and a lowered row, are clean
    assert!(fragment_guard(&a3, &[]).is_empty());
    assert!(fragment_guard(&a3, &[(FRAG_A, "name_matches.\"src/a.rs\" = 2\n")]).is_empty());
}
