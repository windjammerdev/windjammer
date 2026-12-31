//! Shared ratchet vocabulary: ceilings are inequalities (design/generated-files-out-of-git.md, step 3).
//!
//! * PR gate: `measured <= ceiling` per row. A row below its ceiling is a NOTE (`can tighten`), never a failure.
//! * Base guard: with `WJ_RATCHET_BASE=<sha>` (the merge-base with the trunk; `scripts/lib/ratchet-base.sh`) the
//!   ceiling file at HEAD is compared row by row with `git show <base>:<path>`: a row may not be raised, and a new
//!   row may not be non-zero, unless the PR adds an explicit raise marker directly above the row
//!   (`# ratchet-raise <value>: <reason>`). Source-scan ratchets also compare `measured(HEAD) <= measured(base)`, so
//!   slack that an earlier improvement left in a ceiling can never be reused by a regression.
//! * Lowering is done only by `scripts/ratchet-tighten.sh` (the `regenerate*` tests). It never raises a row.
//! * Rows are separated by a blank line so two PRs that edit neighboring rows merge without a conflict. A ceiling
//!   that many PRs edit is a folder (`<name>.d`) of one-row fragment files instead, so two PRs touching different
//!   rows touch different files; `read_ceiling` joins it in byte order of the paths. The base guard parses each
//!   fragment on its own (`read_sources`), so a raise marker never reaches a row in another fragment.
//!
//! `WJ_RATCHET_BASE` is optional: when unset, the base is the merge-base with the trunk refs in `BASE_REFS`, so a
//! plain `cargo test` runs the guard too. In a git checkout with no resolvable base it fails closed. Without git
//! (Colab tarballs, crate packages) only the ceiling check runs and the output says so in one line.
#![allow(dead_code)]

use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;

pub type Counts = BTreeMap<String, u64>;

/// Marker prefix a PR adds above a row to raise it on purpose.
pub const RAISE_MARKER: &str = "# ratchet-raise ";

/// How the rows of a ceiling file are written.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Format {
    /// TOML: `[section]` headers, `"key" = N` or `"key" = "text"` (presence counts as 1) rows, `section."key" = N`
    /// rows (the one-row fragments of a `.d` folder), and `[[allow]]` blocks with `file = ".."` and `max = N`.
    Toml,
    /// `path<TAB>count` lines.
    Tsv,
    /// One entry per line (presence counts as 1).
    Set,
}

/// One ceiling row. `raise` is the value an explicit marker above the row allows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub section: String,
    pub key: String,
    pub value: u64,
    pub raise: Option<u64>,
    /// The full marker line, so a marker that already exists at the base is not "new".
    pub marker: Option<String>,
}

fn parse_marker(line: &str) -> Option<u64> {
    let rest = line.trim().strip_prefix(RAISE_MARKER.trim_end())?.trim_start();
    let (n, _reason) = rest.split_once(':')?;
    n.trim().parse().ok()
}

/// `"key" = value` split at the closing quote (keys and string values may contain `=`); bare `key = value` too.
fn split_row(t: &str) -> Option<(&str, &str)> {
    if let Some(rest) = t.strip_prefix('"') {
        let i = rest.find("\" =")?;
        return Some((&rest[..i], rest[i + 3..].trim()));
    }
    let (k, v) = t.split_once('=')?;
    Some((k.trim(), v.trim()))
}

/// `section."key" = value` (a fragment row): the section and the `"key" = value` rest.
fn dotted_row(t: &str) -> Option<(&str, &str)> {
    let (sec, rest) = t.split_once(".\"")?;
    let ident = !sec.is_empty() && sec.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    ident
        .then(|| (sec, &t[sec.len() + 1..]))
        .filter(|_| rest.contains('"'))
}

fn unquote(s: &str) -> String {
    s.trim().trim_matches('"').to_string()
}

/// Rows of a ceiling file, keyed by `(section, key)`.
pub fn parse_rows(text: &str, format: Format) -> BTreeMap<(String, String), Row> {
    let mut out = BTreeMap::new();
    let (mut section, mut pending, mut file) = (String::new(), None::<String>, None::<String>);
    let mut push = |section: &str, key: String, value: u64, marker: &mut Option<String>| {
        let m = marker.take();
        let raise = m.as_deref().and_then(parse_marker);
        out.insert((section.to_string(), key.clone()), Row { section: section.to_string(), key, value, raise, marker: m });
    };
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with(RAISE_MARKER.trim_end()) {
            pending = Some(t.to_string());
            continue;
        }
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        match format {
            Format::Set => push("", t.to_string(), 1, &mut pending),
            Format::Tsv => {
                if let Some((k, n)) = t.split_once('\t') {
                    push("", k.to_string(), n.trim().parse().unwrap_or(0), &mut pending);
                }
            }
            Format::Toml => {
                if t.starts_with('[') {
                    pending = None;
                }
                if t.starts_with("[[") {
                    section = t.trim_matches(|c| c == '[' || c == ']').to_string();
                    file = None;
                } else if t.starts_with('[') {
                    section = t.trim_matches(|c| c == '[' || c == ']').to_string();
                } else if let Some((sec, rest)) = dotted_row(t) {
                    if sec != "conventions" {
                        if let Some((k, v)) = split_row(rest) {
                            let n = if v.starts_with('"') {
                                1
                            } else {
                                v.parse().unwrap_or(0)
                            };
                            push(sec, unquote(k), n, &mut pending);
                        }
                    }
                } else if let Some((k, v)) = split_row(t) {
                    if section == "allow" {
                        match k {
                            "file" => file = Some(unquote(v)),
                            "max" => {
                                if let Some(f) = file.clone() {
                                    push("allow", f, v.parse().unwrap_or(0), &mut pending);
                                }
                            }
                            _ => {}
                        }
                    } else if section != "conventions" {
                        let n = if v.starts_with('"') { 1 } else { v.parse().unwrap_or(0) };
                        push(&section.clone(), unquote(k), n, &mut pending);
                    }
                }
            }
        }
    }
    out
}

pub type Rows = BTreeMap<(String, String), Row>;

/// One source of a ceiling: the file itself, or one fragment of a `<name>.d` folder. `(path, text)`.
pub type Source = (String, String);

/// Rows of a ceiling read from its sources, each parsed on its own so a raise marker never crosses from one
/// fragment into the next, merged into one map.
pub fn parse_sources(sources: &[Source], format: Format) -> Rows {
    let mut out = Rows::new();
    for (_, text) in sources {
        out.extend(parse_rows(text, format));
    }
    out
}

/// A raise marker in a fragment must sit on the line directly above that fragment's row. Returns one violation
/// per marker that does not (a marker below the row, at the end of the fragment, or above a blank or comment).
pub fn stray_markers(label: &str, path: &str, text: &str) -> Vec<String> {
    let lines: Vec<&str> = text.lines().map(str::trim).collect();
    let is_row = |l: &str| !l.is_empty() && !l.starts_with('#') && !l.starts_with('[');
    lines
        .iter()
        .enumerate()
        .filter(|(_, l)| l.starts_with(RAISE_MARKER.trim_end()))
        .filter(|(i, _)| !lines.get(i + 1).is_some_and(|next| is_row(*next)))
        .map(|(_, l)| {
            format!("  {label}: {path}: `{l}` is not directly above the row of its own fragment")
        })
        .collect()
}

/// Rows whose head value exceeds the base (a new row counts as base 0) without a NEW marker that covers the
/// head value. `Err` lines are the violations, ready to print.
pub fn ceiling_raises(label: &str, base: &str, head: &str, format: Format) -> Vec<String> {
    row_raises(label, &parse_rows(base, format), &parse_rows(head, format))
}

/// `ceiling_raises` over rows already parsed (`parse_sources`).
pub fn row_raises(label: &str, b: &Rows, h: &Rows) -> Vec<String> {
    let mut out = Vec::new();
    for (id, row) in h {
        let base_row = b.get(id);
        let base_value = base_row.map_or(0, |r| r.value);
        if row.value <= base_value {
            continue;
        }
        let fresh = row.marker.is_some() && base_row.and_then(|r| r.marker.as_ref()) != row.marker.as_ref();
        if fresh && row.raise.is_some_and(|allowed| row.value <= allowed) {
            continue;
        }
        out.push(format!(
            "  {label}: [{}] {}: ceiling {} > base {base_value} with no new `{RAISE_MARKER}{}: <reason>` marker above the row",
            id.0, id.1, row.value, row.value
        ));
    }
    out
}

/// Keys a PR raised on purpose (a new marker covering the head value), with the allowed value.
pub fn raise_allowed(
    base: &str,
    head: &str,
    format: Format,
    section: Option<&str>,
) -> BTreeMap<String, u64> {
    rows_raise_allowed(
        &parse_rows(base, format),
        &parse_rows(head, format),
        section,
    )
}

/// `raise_allowed` over rows already parsed (`parse_sources`).
pub fn rows_raise_allowed(b: &Rows, h: &Rows, section: Option<&str>) -> BTreeMap<String, u64> {
    h.iter()
        .filter(|(id, _)| section.is_none_or(|s| id.0 == s))
        .filter(|(id, r)| {
            r.marker.is_some() && b.get(*id).and_then(|x| x.marker.as_ref()) != r.marker.as_ref()
        })
        .filter_map(|(_, r)| r.raise.map(|n| (r.key.clone(), n)))
        .collect()
}

/// `measured(HEAD) <= measured(base)` per key, except keys a new marker raised. Returns violations.
pub fn slack_reuse(
    label: &str,
    head: &Counts,
    base: &Counts,
    allowed: &BTreeMap<String, u64>,
) -> Vec<String> {
    let mut out = Vec::new();
    for (k, &m) in head {
        let b = base.get(k).copied().unwrap_or(0);
        if m > b && !allowed.get(k).is_some_and(|a| m <= *a) {
            out.push(format!("  {label}: {k}: measured {m} at HEAD > {b} at the merge-base (a ceiling's slack is not reusable)"));
        }
    }
    out
}

/// Trunk refs tried, in order, for the merge-base; the same list as `scripts/lib/ratchet-base.sh`.
pub const BASE_REFS: &[&str] = &["origin/next/v0.50.0", "backup/next/v0.50.0", "origin/main", "backup/main"];

fn git_ok(repo: &Path, args: &[&str]) -> Option<String> {
    git_raw(repo, args).map(|s| s.trim().to_string())
}

/// stdout of a successful git command, untrimmed (for `-z` output).
fn git_raw(repo: &Path, args: &[&str]) -> Option<String> {
    let o = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .ok()?;
    o.status
        .success()
        .then(|| String::from_utf8_lossy(&o.stdout).into_owned())
}

/// The base commit for the base guard. `env` is the value of `WJ_RATCHET_BASE`. `Ok(None)` only when `repo` is
/// not a git checkout (Colab tarballs, crate packages), where only the ceiling check can run. In a git checkout
/// the guard always runs: a set variable must name a commit that exists, and an unset one is replaced by the
/// merge-base of HEAD with the first of `BASE_REFS` that resolves. `Err` (fail closed) when none can be found.
pub fn resolve_base(repo: &Path, env: Option<&str>) -> Result<Option<String>, String> {
    if git_ok(repo, &["rev-parse", "--git-dir"]).is_none() {
        return Ok(None);
    }
    if let Some(base) = env.map(str::trim).filter(|s| !s.is_empty()) {
        return match git_ok(repo, &["cat-file", "-e", &format!("{base}^{{commit}}")]) {
            Some(_) => Ok(Some(base.to_string())),
            None => Err(format!("WJ_RATCHET_BASE={base} is not a commit in this checkout")),
        };
    }
    BASE_REFS
        .iter()
        .find_map(|r| git_ok(repo, &["merge-base", "HEAD", r]).filter(|b| !b.is_empty()))
        .map(Some)
        .ok_or_else(|| format!("no merge-base with any of {BASE_REFS:?}"))
}

/// The base commit the ratchet guards compare against (`WJ_RATCHET_BASE`, else computed by `resolve_base`).
/// `None` only without git. Panics (fails closed) in a git checkout where no base can be found: fetch the trunk
/// or set `WJ_RATCHET_BASE` (see `scripts/lib/ratchet-base.sh`).
pub fn base_commit(repo: &Path) -> Option<String> {
    match resolve_base(repo, std::env::var("WJ_RATCHET_BASE").ok().as_deref()) {
        Ok(base) => base,
        Err(e) => panic!(
            "ratchet base guard cannot run: {e}. Fetch the trunk (`git fetch origin next/v0.50.0`) or set \
             WJ_RATCHET_BASE=<merge-base sha> (scripts/lib/ratchet-base.sh)."
        ),
    }
}

/// One line saying the base guard did not run.
pub fn note_no_base(label: &str) {
    eprintln!("ratchet note: {label}: only the ceiling check ran (no git checkout; see scripts/lib/ratchet-base.sh)");
}

/// `git show <base>:<path>`; `None` when the file did not exist at the base.
pub fn git_show(repo: &Path, base: &str, rel: &str) -> Option<String> {
    let o = Command::new("git").arg("-C").arg(repo).arg("show").arg(format!("{base}:{rel}")).output().ok()?;
    o.status.success().then(|| String::from_utf8_lossy(&o.stdout).into_owned())
}

/// Fragment files under `dir` (relative to `repo`), as `/`-separated paths in byte order; `README.md` is not one.
fn fragment_paths(repo: &Path, dir: &str, out: &mut Vec<String>) {
    let Ok(rd) = std::fs::read_dir(repo.join(dir)) else {
        return;
    };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let rel = format!("{dir}/{name}");
        if e.path().is_dir() {
            fragment_paths(repo, &rel, out);
        } else if name != "README.md" {
            out.push(rel);
        }
    }
}

/// The sources of a ceiling at the working tree: the file, or each fragment of a folder of one-row fragments
/// (`<name>.d`) in byte order of their paths. Empty when absent.
pub fn read_sources(repo: &Path, rel: &str) -> Vec<Source> {
    if !repo.join(rel).is_dir() {
        return std::fs::read_to_string(repo.join(rel))
            .map(|t| vec![(rel.to_string(), t)])
            .unwrap_or_default();
    }
    let mut paths = Vec::new();
    fragment_paths(repo, rel, &mut paths);
    paths.sort();
    paths
        .into_iter()
        .map(|p| {
            let text = std::fs::read_to_string(repo.join(&p)).unwrap_or_default();
            (p, text)
        })
        .collect()
}

/// `read_sources` at the commit `base`. A folder that the base does not have yet is read from the file it
/// replaced (`<name>.d` was `<name>.toml`), so the one pull request that splits a file compares against it.
pub fn git_show_sources(repo: &Path, base: &str, rel: &str) -> Vec<Source> {
    let listed = git_raw(
        repo,
        &["ls-tree", "-r", "-z", "--name-only", base, "--", rel],
    )
    .unwrap_or_default();
    let mut paths: Vec<&str> = listed
        .split('\0')
        .filter(|p| !p.is_empty() && *p != "README.md" && !p.ends_with("/README.md"))
        .collect();
    paths.sort();
    if paths.is_empty() {
        let stem_file = rel.strip_suffix(".d").map(|stem| format!("{stem}.toml"));
        return stem_file
            .and_then(|file| git_show(repo, base, &file).map(|t| vec![(file, t)]))
            .unwrap_or_default();
    }
    paths
        .into_iter()
        .map(|p| (p.to_string(), git_show(repo, base, p).unwrap_or_default()))
        .collect()
}

/// Sources joined into one text, each ending with a newline so no fragment runs into the next one's first line.
pub fn join_sources(sources: &[Source]) -> String {
    let mut s = String::new();
    for (_, text) in sources {
        s.push_str(text);
        if !text.is_empty() && !text.ends_with('\n') {
            s.push('\n');
        }
    }
    s
}

/// The text of a ceiling at the working tree: a file, or a folder of one-row fragments (`<name>.d`) joined in
/// byte order of their paths, which reads as one file of `section."key" = N` rows. Empty when absent. Use it to
/// read the values; the base guard parses each fragment on its own (`read_sources`, `parse_sources`).
pub fn read_ceiling(repo: &Path, rel: &str) -> String {
    join_sources(&read_sources(repo, rel))
}

/// Extract `dirs` of the base tree into the empty directory `dest` (`git archive | tar -x`). Callers pass a
/// `Scratch` (tests/common/scratch.rs) so the directory is removed on drop.
pub fn base_tree(repo: &Path, base: &str, dirs: &[&str], dest: &Path) -> bool {
    let Ok(archive) = Command::new("git").arg("-C").arg(repo).arg("archive").arg(base).args(dirs).output() else { return false };
    if !archive.status.success() {
        return false;
    }
    let Ok(mut tar) = Command::new("tar").arg("-x").arg("-C").arg(dest).stdin(std::process::Stdio::piped()).spawn() else { return false };
    use std::io::Write;
    let Some(mut stdin) = tar.stdin.take() else { return false };
    let wrote = stdin.write_all(&archive.stdout).is_ok();
    drop(stdin);
    tar.wait().map(|s| s.success()).unwrap_or(false) && wrote
}

/// Print `can tighten` notes for rows below their ceiling; never fails.
pub fn note_can_tighten(label: &str, stale: &[(String, u64, u64)]) {
    for (k, m, a) in stale {
        eprintln!("ratchet note: can tighten: {label}: {k} {a} -> {m}");
    }
}

/// Same for set-style ceilings (entries that no longer apply).
pub fn note_entries_can_go(label: &str, entries: &[String]) {
    for e in entries {
        eprintln!("ratchet note: can tighten: {label}: remove {e}");
    }
}

/// Render rows with a blank line between them (merge-friendly). `rows` are `(section, key, rendered value)`.
pub fn render_toml_rows(sections: &[(&str, Vec<(String, String)>)]) -> String {
    let mut s = String::new();
    for (section, rows) in sections {
        s.push_str(&format!("\n[{section}]\n"));
        for (k, v) in rows {
            s.push_str(&format!("\n\"{k}\" = {v}\n"));
        }
    }
    s
}

/// A ceiling file the guard checks: path and format.
pub const CEILING_FILES: &[(&str, Format)] = &[
    ("docs/architecture-allowlist.toml", Format::Toml),
    ("docs/heuristic-allowlist.d", Format::Toml),
    ("docs/bare-name-lookup-baseline.toml", Format::Toml),
    ("docs/location-dependence-baseline.toml", Format::Toml),
    ("docs/test-isolation-allowlist.toml", Format::Toml),
    ("docs/reachability-allowlist.toml", Format::Toml),
    ("docs/public-hygiene-allowlist.txt", Format::Set),
    ("docs/testing/tmp-allowlist.txt", Format::Tsv),
    ("tests/ledgers/agent_index_unlisted_methods.txt", Format::Set),
];

/// Every violation of the ceiling-file guard between `base` and the working tree under `repo`. Each fragment of a
/// folder is parsed on its own, and a marker in a fragment must sit directly above that fragment's row.
pub fn guard_files(repo: &Path, base: &str) -> Vec<String> {
    let mut out = Vec::new();
    for (rel, format) in CEILING_FILES {
        let head = read_sources(repo, rel);
        if repo.join(rel).is_dir() {
            for (path, text) in &head {
                out.extend(stray_markers(rel, path, text));
            }
        }
        let base_rows = parse_sources(&git_show_sources(repo, base, rel), *format);
        out.extend(row_raises(rel, &base_rows, &parse_sources(&head, *format)));
    }
    out
}

/// Which ceiling file a base guard reads: its repo-relative path, its row format, and (TOML only) the section
/// whose rows apply.
#[derive(Clone, Copy, Debug)]
pub struct Ceiling<'a> {
    pub rel: &'a str,
    pub format: Format,
    pub section: Option<&'a str>,
}

/// The base guard for a ratchet whose measurement is a function of a source tree: extract `dirs` of the base
/// into `dest` (an empty `Scratch`), measure there with `measure_base(root)`, and require
/// `head <= base` per key unless this PR added a raise marker for the key. Returns the violations (empty when
/// fine or when the guard cannot run, which prints a note).
pub fn check_against_base(
    label: &str,
    repo: &Path,
    ceiling: Ceiling<'_>,
    dirs: &[&str],
    dest: &Path,
    head: &Counts,
    measure_base: &dyn Fn(&Path) -> Counts,
) -> Vec<String> {
    let Some(base) = base_commit(repo) else {
        note_no_base(label);
        return Vec::new();
    };
    if !base_tree(repo, &base, dirs, dest) {
        note_no_base(label);
        return Vec::new();
    }
    let base_measured = measure_base(dest);
    let base_rows = parse_sources(&git_show_sources(repo, &base, ceiling.rel), ceiling.format);
    let head_rows = parse_sources(&read_sources(repo, ceiling.rel), ceiling.format);
    let allowed = rows_raise_allowed(&base_rows, &head_rows, ceiling.section);
    slack_reuse(label, head, &base_measured, &allowed)
}

/// THE ratchet assertion for a scalar count: `actual <= ceiling`, else panic naming the ratchet and printing the
/// offending items. Taking the ceiling as a parameter keeps a ceiling of 0 from tripping
/// `clippy::absurd_extreme_comparisons`, and gives every ratchet one message shape. Below the ceiling is a
/// `can tighten` note (scripts/ratchet-tighten.sh), never a failure.
pub fn assert_ratchet(name: &str, actual: usize, ceiling: usize, offenders: impl FnOnce() -> String) {
    if actual > ceiling {
        panic!("ratchet `{name}` exceeded: {actual} > ceiling {ceiling}. Fix the code (or raise the ceiling on purpose with `# ratchet-raise <value>: <reason>`).\n{}", offenders());
    }
    if actual < ceiling {
        eprintln!("ratchet note: can tighten: {name}: {ceiling} -> {actual}");
    }
}
