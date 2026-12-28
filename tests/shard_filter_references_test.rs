//! Commands written down in the repository (scripts, docs, test messages) that run a test filter in a shard target
//! (`--test all FILTER`, `--test all_2 -- FILTER`) must name the shard that holds the filter's tests: build.rs hashes
//! each module into one of the shard targets, and a filter in the wrong one runs 0 tests. `--test 'all*'` (every shard)
//! needs a filter that matches some module. In scripts and workflows, a run of the whole suite names every shard
//! (`--test 'all*'`, not one of them) and passes `--no-fail-fast`, or the first failing shard hides the rest.

#[path = "../build_support/test_modules.rs"]
mod test_modules;

use regex::Regex;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use test_modules::{discover_test_modules, shard_of, SHARD_ENTRIES};

/// The names a filter can match in each shard: module names, and the `fn` / `mod` names inside their files.
struct Shards {
    modules: Vec<HashSet<String>>,
    idents: Vec<HashSet<String>>,
}

impl Shards {
    fn from_tests_dir(tests: &Path) -> Shards {
        let ident = Regex::new(r"\b(?:fn|mod)\s+([A-Za-z_][A-Za-z0-9_]*)").unwrap();
        let mut s = Shards { modules: vec![HashSet::new(); SHARD_ENTRIES.len()], idents: vec![HashSet::new(); SHARD_ENTRIES.len()] };
        for m in discover_test_modules(tests).unwrap() {
            let k = shard_of(&m.name);
            let src = fs::read_to_string(tests.join(&m.rel_path)).unwrap_or_default();
            s.idents[k].extend(ident.captures_iter(&src).map(|c| c[1].to_string()));
            s.modules[k].insert(m.name);
        }
        s
    }

    /// libtest matches a filter as a substring of `module::path::name`
    fn matches(&self, filter: &str, k: usize) -> bool {
        let first = filter.split("::").next().unwrap_or("");
        if filter.contains("::") {
            self.modules[k].contains(first) || self.idents[k].contains(first)
        } else {
            self.modules[k].iter().any(|m| m.contains(filter)) || self.idents[k].iter().any(|i| i.contains(filter))
        }
    }
}

/// One `--test TARGET ...` command found in a line.
#[derive(Debug, PartialEq)]
struct Command {
    target: String,
    /// filters written out (snake_case names, `a::b`)
    filters: Vec<String>,
    /// a filter computed at run time (`"$@"`, `${filter}`) or a placeholder (`<filter>`): counts as a filter, not checked
    /// by name
    dynamic_filter: bool,
    flags: Vec<String>,
}

/// cargo and libtest options that take a value
const VALUE_FLAGS: [&str; 18] = [
    "--features", "-F", "-p", "--package", "--profile", "--target", "-j", "--jobs", "--logfile", "--test-threads",
    "--skip", "--format", "--color", "--manifest-path", "--output-path", "-Z", "--bin", "--example",
];

struct Patterns {
    head: Regex,
    name: Regex,
    end: Regex,
    start: Regex,
}

fn patterns() -> &'static Patterns {
    static P: OnceLock<Patterns> = OnceLock::new();
    P.get_or_init(|| Patterns {
        head: Regex::new(r"--test\s+(\S+)").unwrap(),
        name: Regex::new(r"^[a-z_][a-z0-9_]*(::[a-z0-9_]*)*$").unwrap(),
        // the command ends at a shell operator, a redirection, a closing paren or backtick, or an escaped newline
        end: Regex::new(r"[|;&>`)]|\\n|\\$").unwrap(),
        // and starts after one
        start: Regex::new(r"[|;&`(]").unwrap(),
    })
}

fn commands_in(line: &str) -> Vec<Command> {
    let p = patterns();
    let mut out = Vec::new();
    for c in p.head.captures_iter(line) {
        let target = c[1].trim_matches(|ch| ch == '\'' || ch == '"').to_string();
        if !(SHARD_ENTRIES.contains(&target.as_str()) || target == "all*") {
            continue;
        }
        let whole = c.get(0).unwrap();
        let before = &line[..whole.start()];
        let opened = before.trim_end().strip_suffix(['"', '\'']);
        if opened.is_some_and(|b| b.ends_with('*') || b.contains("grep ") || b.contains("case ")) {
            // a string that starts at `--test` in a `case` or `grep` is a pattern matched against arguments
            continue;
        }
        let before = p.start.find_iter(before).last().map_or(before, |m| &before[m.end()..]);
        let mut cmd = Command { target, filters: Vec::new(), dynamic_filter: false, flags: Vec::new() };
        cmd.flags.extend(before.split_whitespace().filter(|t| t.starts_with('-')).map(String::from));
        let rest = &line[whole.end()..];
        let rest = p.end.find(rest).map_or(rest, |m| &rest[..m.start()]);
        let mut takes_value = false;
        for raw in rest.split_whitespace() {
            let raw = raw.trim_end_matches([',', '.']);
            if raw.starts_with('#') {
                break; // a comment
            }
            let opening = raw.len() - raw.trim_start_matches(['"', '\'']).len();
            let tok = raw.trim_matches(['"', '\'']);
            // a quote that closes more than the token opened ends the string the command was written in
            let closes_outer = raw.len() - raw.trim_end_matches(['"', '\'']).len() > opening;
            if takes_value {
                takes_value = false;
            } else if tok.contains('$') || tok.starts_with('<') {
                // computed at run time, or a placeholder for one
                cmd.dynamic_filter = true;
            } else if tok == "--" {
            } else if tok.starts_with('-') {
                takes_value = VALUE_FLAGS.contains(&tok);
                cmd.flags.push(tok.to_string());
            } else if p.name.is_match(tok) {
                cmd.filters.push(tok.to_string());
            } else {
                // prose or a placeholder (`<filter>`): the command is over
                break;
            }
            if closes_outer {
                break;
            }
        }
        out.push(cmd);
    }
    out
}

/// The problems of one command at `place`.
fn problems(cmd: &Command, shards: &Shards, in_script: bool, place: &str) -> Vec<String> {
    let mut out = Vec::new();
    let all: Vec<usize> = (0..SHARD_ENTRIES.len()).collect();
    let mine: Vec<usize> = match SHARD_ENTRIES.iter().position(|s| *s == cmd.target) {
        Some(k) => vec![k],
        None => all.clone(),
    };
    for f in &cmd.filters {
        if mine.iter().any(|k| shards.matches(f, *k)) {
            continue;
        }
        let elsewhere: Vec<&str> = all.iter().filter(|k| shards.matches(f, **k)).map(|k| SHARD_ENTRIES[*k]).collect();
        out.push(if elsewhere.is_empty() {
            format!("{place}: `--test {} {f}`: no test module matches `{f}`", cmd.target)
        } else {
            format!("{place}: `--test {} {f}`: `{f}` is in {}; write `--test 'all*'`", cmd.target, elsewhere.join(", "))
        });
    }
    let unfiltered = cmd.filters.is_empty() && !cmd.dynamic_filter;
    let quiet = ["--no-run", "--list", "--no-fail-fast"].iter().any(|f| cmd.flags.iter().any(|g| g == f));
    let builds_only = ["--no-run", "--list"].iter().any(|f| cmd.flags.iter().any(|g| g == f));
    if in_script && cmd.target == "all*" && unfiltered && !quiet {
        out.push(format!("{place}: a whole-suite `--test 'all*'` run without `--no-fail-fast` stops at the first failing shard"));
    }
    if in_script && cmd.target != "all*" && unfiltered && !builds_only {
        out.push(format!(
            "{place}: `--test {}` without a filter runs one shard of the suite; write `--no-fail-fast --test 'all*'`",
            cmd.target
        ));
    }
    out
}

/// Directories the scan skips: build output, and fixtures that replay recorded command lines verbatim
/// (tests/py_ports holds the original shell scripts' recorded invocations).
const SKIP_DIRS: [&str; 6] = [".git", "target", "node_modules", "tests/fixtures", "tests/drift_corpus", "tests/py_ports"];
const EXTENSIONS: [&str; 10] = ["md", "sh", "rs", "wj", "yml", "yaml", "toml", "txt", "py", "json"];
/// this file: its own tests spell out wrong commands on purpose
const SELF: &str = "tests/shard_filter_references_test.rs";

fn text_files(root: &Path, dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let p = e.path();
        let rel = p.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
        if p.is_dir() {
            if !SKIP_DIRS.contains(&rel.as_str()) {
                text_files(root, &p, out);
            }
        } else if rel != SELF && p.extension().is_some_and(|x| EXTENSIONS.contains(&x.to_string_lossy().as_ref())) {
            out.push(p);
        }
    }
}

/// Lines with their `\`-continuations joined, numbered by their first line.
fn logical_lines(text: &str) -> Vec<(usize, String)> {
    let mut out: Vec<(usize, String)> = Vec::new();
    let mut open = false;
    for (i, l) in text.lines().enumerate() {
        if open {
            let last = out.last_mut().unwrap();
            last.1.push(' ');
            last.1.push_str(l.trim_end_matches('\\'));
        } else {
            out.push((i + 1, l.trim_end_matches('\\').to_string()));
        }
        open = l.ends_with('\\');
    }
    out
}

#[test]
fn every_written_shard_filter_names_the_shard_that_holds_it() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let shards = Shards::from_tests_dir(&root.join("tests"));
    let mut files = Vec::new();
    text_files(root, root, &mut files);
    files.sort();
    let mut found = 0;
    let mut bad = Vec::new();
    for f in files {
        let Ok(text) = fs::read_to_string(&f) else { continue };
        let rel = f.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
        let in_script = (rel.starts_with("scripts/") || rel.starts_with(".github/")) && !rel.ends_with(".md");
        if !text.contains("--test") {
            continue;
        }
        for (n, line) in logical_lines(&text) {
            if !line.contains("--test") {
                continue;
            }
            for cmd in commands_in(&line) {
                found += 1;
                bad.extend(problems(&cmd, &shards, in_script, &format!("{rel}:{n}")));
            }
        }
    }
    assert!(found > 50, "the scan found only {found} `--test all...` commands: is it reading the repository?");
    assert!(bad.is_empty(), "{} written test command(s) would run the wrong shard:\n{}", bad.len(), bad.join("\n"));
}

fn fake_shards() -> Shards {
    let set = |xs: &[&str]| xs.iter().map(|x| x.to_string()).collect::<HashSet<String>>();
    let mut s = Shards { modules: vec![HashSet::new(); SHARD_ENTRIES.len()], idents: vec![HashSet::new(); SHARD_ENTRIES.len()] };
    s.modules[0] = set(&["multi_target_tests", "a_test"]);
    s.idents[0] = set(&["runs_a"]);
    s.modules[2] = set(&["gpu_offload_test"]);
    s.idents[2] = set(&["refused_loops", "inner"]);
    s
}

fn problems_of(line: &str, in_script: bool) -> Vec<String> {
    let shards = fake_shards();
    commands_in(line).iter().flat_map(|c| problems(c, &shards, in_script, "x")).collect()
}

#[test]
fn a_filter_in_another_shard_is_reported_with_the_shard_that_holds_it() {
    let p = problems_of("cargo test --release --test all gpu_offload >log", false);
    assert_eq!(p, vec!["x: `--test all gpu_offload`: `gpu_offload` is in all_2; write `--test 'all*'`"]);
    let p = problems_of("cargo test --test all -- gpu_offload_test::refused_loops", false);
    assert_eq!(p.len(), 1, "{p:?}");
    let p = problems_of("cargo test --release --test all \"gpu_offload_test::refused_loops\" -- --ignored >\"$log\"", true);
    assert_eq!(p.len(), 1, "a quoted filter is still a name: {p:?}");
    let p = problems_of("    \"regenerate: cargo test --test all gpu_offload\",", false);
    assert_eq!(p.len(), 1, "a command inside a string literal: {p:?}");
}

#[test]
fn a_filter_in_its_own_shard_or_any_shard_for_the_glob_passes() {
    assert!(problems_of("cargo test --release --test all multi_target_tests --verbose", false).is_empty());
    assert!(problems_of("cargo test --test all_2 -- inner::x", false).is_empty());
    assert!(problems_of("cargo test --release --test 'all*' gpu_offload_test::refused_loops -- --nocapture", true).is_empty());
    assert!(problems_of("`cargo test --test 'all*' runs_a`", false).is_empty());
}

#[test]
fn a_filter_that_matches_no_module_is_reported() {
    assert_eq!(
        problems_of("cargo test --test 'all*' -- gone_module::t", false),
        vec!["x: `--test all* gone_module::t`: no test module matches `gone_module::t`"]
    );
}

#[test]
fn placeholders_prose_and_dynamic_filters_are_not_names() {
    assert!(problems_of("Run: `cargo test --release --test 'all*' <filter>`", false).is_empty());
    assert!(problems_of("//   wj run check.wj --release --test 'all*' -- <filter>", true).is_empty(), "a placeholder filter");
    assert!(problems_of("cargo test --test all, unguarded, fails", false).is_empty());
    assert!(problems_of("cargo test --release --test 'all*' -q -- \"$@\" >\"$log\"", true).is_empty());
    assert!(problems_of("cargo test --release --test all --features skip_fixtures -- --nocapture", false).is_empty());
    assert!(problems_of("case \" $* \" in *\" --test all \"*) apply=0 ;; esac", true).is_empty(), "a match pattern");
    assert!(problems_of("grep -q -- \"--test all_1 \" \"$T/args.log\"", true).is_empty(), "a match pattern");
    assert_eq!(problems_of("ROUTE='--test all -- gpu_offload'", true).len(), 1, "an assignment is a command");
}

#[test]
fn a_whole_suite_script_run_needs_no_fail_fast() {
    assert_eq!(problems_of("cargo test --release --test 'all*' >\"$log\"", true).len(), 1);
    assert!(problems_of("cargo test --release --test 'all*' >\"$log\"", false).is_empty(), "docs are not scripts");
    assert!(problems_of("cargo test --release --no-fail-fast --test 'all*'", true).is_empty());
    assert!(problems_of("cargo test --release --test 'all*' --no-run -q", true).is_empty());
}

#[test]
fn a_script_that_runs_one_shard_unfiltered_is_reported() {
    let p = problems_of("wj run check_test_ratchet.wj --release --test all", true);
    assert_eq!(p, vec!["x: `--test all` without a filter runs one shard of the suite; write `--no-fail-fast --test 'all*'`"]);
    assert!(problems_of("cargo test --release --test all --no-run", true).is_empty(), "a prebuild");
    assert!(problems_of("cargo test --release --test all multi_target_tests", true).is_empty(), "filtered");
}

#[test]
fn continued_lines_are_one_command() {
    let lines = logical_lines("cargo mutants -- --release --test 'all*' -- \\\n    gpu_offload_test::refused_loops\nnext");
    assert_eq!(lines.len(), 2);
    assert_eq!(commands_in(&lines[0].1)[0].filters, vec!["gpu_offload_test::refused_loops"]);
}

/// A test that re-runs its own binary (`current_exe()`) reaches only modules in its own shard: a filter naming a module in
/// another shard (`"module::..."`, or the bare `"module"` passed to `.arg` / `.args`) runs nothing in the child. Under
/// `--exact` libtest matches the whole `module::name` path, so a literal filter in an `.args([...])` list holding
/// `"--exact"` must name its module.
fn child_filter_problems(module: &str, src: &str, shards: &Shards) -> Vec<String> {
    if !src.contains("current_exe()") {
        return Vec::new();
    }
    let prefixed = Regex::new(r#""([A-Za-z_][A-Za-z0-9_]*)::"#).unwrap();
    let bare = Regex::new(r#""([A-Za-z_][A-Za-z0-9_]*)""#).unwrap();
    let list = Regex::new(r#"\.args\(\s*\[([^\[\]]*)\]|\.arg\(\s*("[^"]*")\s*\)"#).unwrap();
    let lists: Vec<String> = list.captures_iter(src).map(|l| l.get(1).or(l.get(2)).unwrap().as_str().to_string()).collect();
    let literal = Regex::new(r#""([^"]*)""#).unwrap();
    let shard_holding = |name: &str| (0..SHARD_ENTRIES.len()).find(|&k| shards.modules[k].contains(name));
    let own = shard_holding(module).unwrap_or_else(|| shard_of(module));
    let mut out = Vec::new();
    let mut check = |name: &str, written: String| {
        if let Some(k) = shard_holding(name) {
            if k != own {
                out.push(format!(
                    "{module} ({}) re-runs its binary on `{written}`, which is in {}: pin both to one shard in build_support/test_modules.rs",
                    SHARD_ENTRIES[own], SHARD_ENTRIES[k]
                ));
            }
        }
    };
    for c in prefixed.captures_iter(src) {
        check(&c[1], format!("{}::", &c[1]));
    }
    for c in lists.iter().flat_map(|l| bare.captures_iter(l)) {
        check(&c[1], c[1].to_string());
    }
    for l in lists.iter().filter(|l| l.contains("\"--exact\"")) {
        for c in literal.captures_iter(l) {
            let f = &c[1];
            if !f.starts_with('-') && !f.contains('{') && !f.contains("::") {
                out.push(format!("{module}: `--exact {f}` matches no test: libtest compares the whole path, write `{module}::{f}`"));
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

#[test]
fn a_test_that_reruns_its_binary_names_only_modules_of_its_shard() {
    let tests = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    let shards = Shards::from_tests_dir(&tests);
    let mut rerunning = 0;
    let mut bad = Vec::new();
    for m in discover_test_modules(&tests).unwrap() {
        if Path::new("tests").join(&m.rel_path) == Path::new(SELF) {
            continue; // its own tests spell out wrong filters on purpose
        }
        let src = fs::read_to_string(tests.join(&m.rel_path)).unwrap_or_default();
        rerunning += usize::from(src.contains("current_exe()"));
        bad.extend(child_filter_problems(&m.name, &src, &shards));
    }
    assert!(rerunning >= 3, "found only {rerunning} tests that re-run their binary: is the scan reading tests/?");
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

#[test]
fn a_child_filter_in_another_shard_is_reported() {
    let shards = fake_shards();
    let src = r#"Command::new(std::env::current_exe().unwrap()).args(["gpu_offload_test::", "a_test::x", "std::env"])"#;
    let got = child_filter_problems("a_test", src, &shards);
    assert_eq!(got.len(), 1, "{got:?}");
    assert!(got[0].contains("`gpu_offload_test::`, which is in all_2"), "{got:?}");
    assert!(child_filter_problems("a_test", &src.replace("current_exe", "other"), &shards).is_empty());
}

#[test]
fn a_bare_module_child_filter_in_another_shard_is_reported() {
    let shards = fake_shards();
    let src = r#"Command::new(std::env::current_exe().unwrap()).args(["gpu_offload_test", "--nocapture"])"#;
    let got = child_filter_problems("a_test", src, &shards);
    assert_eq!(got.len(), 1, "{got:?}");
    assert!(got[0].contains("`gpu_offload_test`, which is in all_2"), "{got:?}");
    let own = r#"Command::new(std::env::current_exe().unwrap()).args(["multi_target_tests", "std", "--nocapture"])"#;
    assert!(child_filter_problems("a_test", own, &shards).is_empty(), "a module of its own shard, or no module at all");
}

#[test]
fn an_exact_child_filter_must_be_a_full_name_in_its_shard() {
    let shards = fake_shards();
    let exe = "Command::new(std::env::current_exe().unwrap())";
    let bare = format!(r#"{exe}.args(["--exact", "runs_a", "--nocapture"])"#);
    let got = child_filter_problems("a_test", &bare, &shards);
    assert_eq!(got.len(), 1, "{got:?}");
    assert!(got[0].contains("`--exact runs_a`"), "{got:?}");
    let after = format!(r#"{exe}.args(["runs_a", "--exact"])"#);
    assert_eq!(child_filter_problems("a_test", &after, &shards).len(), 1, "the filter may come before --exact");
    let elsewhere = format!(r#"{exe}.args(["--exact", "gpu_offload_test::inner"])"#);
    assert_eq!(child_filter_problems("a_test", &elsewhere, &shards).len(), 1);
    for ok in [r#"["--exact", "a_test::runs_a"]"#, r#"["--exact", &format!("a_test::{name}")]"#, r#"[name.as_str(), "--exact"]"#] {
        assert!(child_filter_problems("a_test", &format!("{exe}.args({ok})"), &shards).is_empty(), "{ok}");
    }
}
