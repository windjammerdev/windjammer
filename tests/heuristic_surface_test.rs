//! Heuristic-surface ratchet: is convergence shrinking the name-based guessing, or growing it?
//!
//! Counts, per file in `COUNTED_DIRS`, every way the code decides something by a spelling. Three counts are old
//! (`tests/common/heuristic_scan.rs`): name literals compared or searched (`name_matches`), name literals as match-arm
//! patterns (`match_arm_names`) and `*fallback*` / `*legacy*` identifiers (`fallback_legacy`). Six see the forms that those
//! miss (`tests/common/heuristic_forms.rs`): `matches_list_names`, `pattern_names`, `name_lists` (one row per table),
//! `other_comparisons`, `name_test_calls` and `rust_text_searches`. `elsewhere` holds one row for every other file of
//! `src/`, all forms together, so a guess that moves out of the counted directories is not a guess less.
//! `tool_words` holds the literals that look like names and guess nothing: a word that a tool or the file system defines
//! (a cfg key, a file extension, a word of Go). Each has a row of its own, `file::word`, that says who defines it.
//! The numbers in `docs/heuristic-allowlist.toml` are CEILINGS: measured must stay `<=` them (a lower
//! measurement only prints `can tighten`), and with `WJ_RATCHET_BASE` set also `<=` the count at the merge-base.
//! The totals are published in `docs/spec/convergence-burndown.md` and must match the allow-list.
//!
//! `WJ_HEURISTIC_SITES=src/ir cargo test --release --test all heuristic_surface_test::report_sites -- --nocapture` prints
//! every counted site under a path with its line.
//! Lower the ceilings after a deletion with `scripts/ratchet-tighten.sh`.

#[path = "common/arch_scan.rs"]
mod arch_scan;
#[path = "common/heuristic_forms.rs"]
mod heuristic_forms;
#[path = "common/heuristic_scan.rs"]
mod heuristic_scan;
#[path = "common/ratchet.rs"]
mod ratchet;
#[path = "common/scratch.rs"]
mod scratch;

use arch_scan::{compare, format_diff, strip_code, Counts, SrcFile};
use heuristic_forms::{form_hits, is_test_only, shared_names, test_only_paths, Form, SharedNames};
use heuristic_scan::{
    count_file, counted_literal, hits, spells_name, string_literals, test_module_ranges, Exempt,
    FileCounts, HitKind,
};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

const ALLOWLIST_PATH: &str = "docs/heuristic-allowlist.toml";
const WJ: &str = env!("CARGO_BIN_EXE_wj");
const BURNDOWN_PATH: &str = "docs/spec/convergence-burndown.md";
/// The compiler's deciding directories, the interpreter, and the shared modules a name could move to.
const COUNTED_DIRS: &[&str] = &[
    "src/codegen/",
    "src/analyzer/",
    "src/ir/",
    "src/typing/",
    "src/type_inference/",
    "src/interpreter/",
    "src/stdlib_surface/",
    "src/resolve/",
    "src/intrinsics/",
    "src/type_classification.rs",
    "src/parser/ast/",
];
/// Where generated Rust text is searched instead of the fact that wrote it.
const RUST_TEXT_DIR: &str = "src/codegen/rust/";
/// Tables that a test writes from the declarations: the file and the test. No one keeps those names by hand.
const GENERATED_TABLES: &[(&str, &str)] = &[
    (
        "src/stdlib_surface/std_functions_table.rs",
        "tests/std_functions_surface_test.rs",
    ),
    (
        "src/codegen/go/emit/runtime_names.rs",
        "tests/go_runtime_names_test.rs",
    ),
];
/// The allow-list sections of the counted directories, with the names the burn-down publishes.
const SECTIONS: [(&str, &str); 9] = [
    ("name_matches", "H-NAME-MATCHES"),
    ("match_arm_names", "H-MATCH-ARM-NAMES"),
    ("fallback_legacy", "H-FALLBACK-LEGACY"),
    ("matches_list_names", "H-MATCHES-LIST-NAMES"),
    ("pattern_names", "H-PATTERN-NAMES"),
    ("name_lists", "H-NAME-LISTS"),
    ("other_comparisons", "H-OTHER-COMPARISONS"),
    ("name_test_calls", "H-NAME-TEST-CALLS"),
    ("rust_text_searches", "H-RUST-TEXT-SEARCHES"),
];
/// Every form in the rest of `src/`, one row per file: a guess that moves out of a counted directory shows up here.
const ELSEWHERE: &str = "elsewhere";
/// Words that a tool or the file system defines, one row per file and word. A word leaves the other sections only where
/// its row names it, up to the row's number; every other word in the same file still counts as a guess.
const TOOL_WORDS: &str = "tool_words";
/// Who can define a tool word; the reason above each row starts with one of them.
const TOOL_WORD_OWNERS: &[&str] = &[
    "cfg word of rustc",
    "ABI name of Rust",
    "file extension",
    "directory name",
    "test switch of the interpreter",
    "word of the target language",
    "prefix of generated names",
];
/// What has no literal to name in a `tool_words` row.
const NO_LITERAL: &[&str] = &["fallback_legacy", "name_test_calls", "rust_text_searches"];

fn all_sections() -> impl Iterator<Item = &'static str> {
    SECTIONS
        .iter()
        .map(|(s, _)| *s)
        .chain([ELSEWHERE, TOOL_WORDS])
}

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

// ---------------------------------------------------------------------------------------------
// Allow-list
// ---------------------------------------------------------------------------------------------

#[derive(serde::Deserialize, Default)]
struct Allowlist {
    /// Documented conventions a literal may spell: `name = "doc path that documents it"`.
    #[serde(default)]
    conventions: BTreeMap<String, String>,
    #[serde(flatten)]
    sections: BTreeMap<String, Counts>,
}

impl Allowlist {
    fn section(&self, s: &str) -> Counts {
        self.sections.get(s).cloned().unwrap_or_default()
    }
}

fn load_allowlist() -> Allowlist {
    let Ok(text) = std::fs::read_to_string(root().join(ALLOWLIST_PATH)) else {
        return Allowlist::default();
    };
    toml::from_str(&text).expect("docs/heuristic-allowlist.toml parses")
}

// ---------------------------------------------------------------------------------------------
// Measurement
// ---------------------------------------------------------------------------------------------

/// File stems and directory names under `std/`: the Windjammer std module names.
fn wj_std_modules() -> Vec<String> {
    let Ok(rd) = std::fs::read_dir(root().join("std")) else {
        return Vec::new();
    };
    rd.flatten()
        .filter_map(|e| {
            let p = e.path();
            let stem = p.file_stem()?.to_string_lossy().to_string();
            (p.is_dir() || p.extension().is_some_and(|x| x == "wj" || x == "wji")).then_some(stem)
        })
        .collect()
}

/// What the allow-list tells the scan: the names that never count, and the rows of the tool words.
struct Rules {
    exempt: Exempt,
    tool_words: BTreeSet<String>,
}

impl Rules {
    fn without_tool_words(exempt: Exempt) -> Rules {
        Rules {
            exempt,
            tool_words: BTreeSet::new(),
        }
    }
}

fn rules(a: &Allowlist) -> Rules {
    Rules {
        exempt: Exempt::new(wj_std_modules(), a.conventions.keys().cloned()),
        tool_words: a.section(TOOL_WORDS).into_keys().collect(),
    }
}

fn is_counted_dir(rel: &str) -> bool {
    COUNTED_DIRS.iter().any(|d| rel.starts_with(d))
}

/// One counted site: the section and row it counts in, its line and its text.
struct Site {
    section: &'static str,
    row: String,
    line: usize,
    text: String,
}

/// Every counted site of a file, the older counts first.
fn sites_in(f: &SrcFile, rules: &Rules, shared: &SharedNames) -> Vec<Site> {
    let ex = &rules.exempt;
    let site = |section: &'static str, table: &str, line: usize, text: String| {
        let word = format!("{}::{text}", f.rel);
        if !NO_LITERAL.contains(&section) && rules.tool_words.contains(&word) {
            Site {
                section: TOOL_WORDS,
                row: word,
                line,
                text,
            }
        } else if is_counted_dir(&f.rel) {
            // a list has a row of its own: `src/file.rs::TABLE`
            let row = if section == "name_lists" {
                format!("{}::{table}", f.rel)
            } else {
                f.rel.clone()
            };
            Site {
                section,
                row,
                line,
                text,
            }
        } else {
            Site {
                section: ELSEWHERE,
                row: f.rel.clone(),
                line,
                text,
            }
        }
    };
    let mut out: Vec<Site> = hits(&f.raw, &f.code, ex)
        .into_iter()
        .map(|h| {
            let section = match h.kind {
                HitKind::NameMatch => "name_matches",
                HitKind::MatchArmName => "match_arm_names",
                HitKind::FallbackLegacy => "fallback_legacy",
            };
            site(section, "", h.line, h.text)
        })
        .collect();
    let code: Vec<char> = f.code.chars().collect();
    let lits = string_literals(&f.raw.chars().collect::<Vec<char>>());
    let skip = test_module_ranges(&code);
    let in_test = |p: usize| skip.iter().any(|&(a, b)| p >= a && p <= b);
    let counted = |i: usize| counted_literal(&code, &lits, i);
    let generated = GENERATED_TABLES.iter().any(|(file, _)| *file == f.rel);
    for h in form_hits(
        &f.raw,
        &f.code,
        ex,
        shared,
        &in_test,
        &counted,
        f.rel.starts_with(RUST_TEXT_DIR),
    ) {
        if !(generated && h.form == Form::NameList) {
            let line = 1 + code[..h.at].iter().filter(|c| **c == '\n').count();
            out.push(site(section_of(h.form), &h.table, line, h.text));
        }
    }
    out
}

/// What a file's scan needs to know about the other files, from every file that is not test code.
fn shared_of(files: &[&SrcFile], ex: &Exempt) -> SharedNames {
    let mut all = SharedNames::default();
    for f in files {
        let skip = test_module_ranges(&f.code.chars().collect::<Vec<char>>());
        let own = shared_names(&f.raw, &f.code, ex, &|p| {
            skip.iter().any(|&(a, b)| p >= a && p <= b)
        });
        all.name_constants.extend(own.name_constants);
        for (name, positions) in own.comparing_fns {
            all.comparing_fns.entry(name).or_default().extend(positions);
        }
    }
    all
}

fn section_of(form: Form) -> &'static str {
    match form {
        Form::MatchesListName => "matches_list_names",
        Form::PatternName => "pattern_names",
        Form::NameList => "name_lists",
        Form::OtherComparison => "other_comparisons",
        Form::NameTestCall => "name_test_calls",
        Form::RustTextSearch => "rust_text_searches",
    }
}

/// Every counted site of a source tree, without the files that only tests compile.
fn sites(files: &[SrcFile], rules: &Rules) -> Vec<Site> {
    let test_only: Vec<String> = files
        .iter()
        .flat_map(|f| test_only_paths(&f.rel, &f.raw, &f.code))
        .collect();
    let files: Vec<&SrcFile> = files
        .iter()
        .filter(|f| !is_test_only(&f.rel, &test_only))
        .collect();
    let shared = shared_of(&files, &rules.exempt);
    files
        .iter()
        .flat_map(|f| sites_in(f, rules, &shared))
        .collect()
}

fn measure_files(files: &[SrcFile], rules: &Rules) -> BTreeMap<&'static str, Counts> {
    let mut out: BTreeMap<&'static str, Counts> =
        all_sections().map(|s| (s, Counts::new())).collect();
    for site in sites(files, rules) {
        *out.get_mut(site.section)
            .unwrap()
            .entry(site.row)
            .or_default() += 1;
    }
    out
}

/// The measurement of this checkout, made once.
fn measure() -> &'static BTreeMap<&'static str, Counts> {
    static HEAD: OnceLock<BTreeMap<&'static str, Counts>> = OnceLock::new();
    HEAD.get_or_init(|| {
        measure_files(
            &arch_scan::load_src_files(&root()),
            &rules(&load_allowlist()),
        )
    })
}

/// The measurement of the merge-base, extracted at `tree`, made once with this checkout's scan.
fn measure_base(tree: &Path) -> &'static BTreeMap<&'static str, Counts> {
    static BASE: OnceLock<BTreeMap<&'static str, Counts>> = OnceLock::new();
    BASE.get_or_init(|| measure_files(&arch_scan::load_src_files(tree), &rules(&load_allowlist())))
}

fn total(c: &Counts) -> u64 {
    c.values().sum()
}

// ---------------------------------------------------------------------------------------------
// Scanner unit tests (hand-counted snippets are the oracle)
// ---------------------------------------------------------------------------------------------

fn counts_of(src: &str) -> FileCounts {
    count_file(src, &strip_code(src), &Exempt::new(Vec::new(), Vec::new()))
}

#[test]
fn literal_lexer_skips_comments_char_literals_and_lifetimes() {
    let chars: Vec<char> = "// \"a\"\nfn f<'a>(c: char) -> &'a str { let q = '\"'; /* \"b\" */ r#\"c\"# ; \"d\\\"e\" }".chars().collect();
    let texts: Vec<String> = string_literals(&chars)
        .into_iter()
        .map(|l| l.text)
        .collect();
    assert_eq!(texts, vec!["c".to_string(), "d\\\"e".to_string()]);
}

#[test]
fn spells_name_accepts_identifiers_paths_and_prefixes_only() {
    for yes in [
        "Widget",
        "app_",
        "Vec<",
        "::new",
        ".clone",
        "std::fs",
        "a::B::c",
        "to_string(",
    ] {
        assert!(spells_name(yes), "{yes} spells a name");
    }
    for no in [
        "",
        "_ ",
        "a b",
        "1x",
        "{}",
        "fn main() {",
        "&mut ",
        "->",
        "0",
        "Vec<int>",
    ] {
        assert!(!spells_name(no), "{no:?} does not spell a name");
    }
}

#[test]
fn name_comparisons_are_counted_in_every_form() {
    let src = r#"
fn f(n: &str) -> bool {
    n == "Widget" || "Gadget" != n || n.starts_with("app_") || n.ends_with("Map")
        || n.contains(&"Shared") || n.strip_prefix("desktop_").is_some() || n.strip_suffix("SI").is_some()
}"#;
    assert_eq!(
        counts_of(src),
        FileCounts {
            name_matches: 7,
            match_arm_names: 0,
            fallback_legacy: 0
        }
    );
}

#[test]
fn match_arm_name_patterns_are_counted_including_alternatives_options_and_guards() {
    let src = r#"
fn f(n: Option<&str>) -> u8 {
    match n {
        Some("Alpha") => 1,
        Some("Beta" | "Gamma") => 2,
        Some("Delta") if true => 3,
        _ => 0,
    }
}
fn g(n: &str) -> u8 { match n { "Epsilon" | "Zeta" => 1, _ => 0 } }"#;
    assert_eq!(counts_of(src).match_arm_names, 6);
}

#[test]
fn non_name_literals_and_other_uses_are_not_counted() {
    let src = r#"
fn f(n: &str, out: &mut String) -> bool {
    out.push_str("Widget");
    let s = format!("{}::new", n);
    let v = vec!["Gadget"];
    let c = n.split(',').count() == 2 || n.contains(", ") || n.starts_with('x') || n == "a b";
    c || v.is_empty() || s.is_empty() || n.ends_with(" {")
}"#;
    assert_eq!(counts_of(src), FileCounts::default());
}

#[test]
fn closures_and_boolean_or_are_not_match_arms() {
    let src = r#"fn f(v: Vec<u8>, b: bool, n: &str) -> bool { let _x: Vec<&str> = v.iter().map(|_| "Name").collect(); b || n == "Other" }"#;
    let c = counts_of(src);
    assert_eq!((c.match_arm_names, c.name_matches), (0, 1));
}

#[test]
fn exempt_vocabulary_covers_keywords_primitives_std_modules_and_conventions() {
    let ex = Exempt::new(vec!["http".to_string()], vec!["main".to_string()]);
    for word in [
        "self", "Self", "int", "string", "usize", "f32", "std", "std::fs", "http", "main", "Vec<",
    ] {
        let src = format!("fn f(n: &str) -> bool {{ n == \"{word}\" }}");
        let c = count_file(&src, &strip_code(&src), &ex);
        let expected = u64::from(word == "Vec<");
        assert_eq!(c.name_matches, expected, "{word}");
    }
}

#[test]
fn fallback_and_legacy_identifiers_are_counted() {
    let src = "fn legacy_width() {}\nfn decide() { if x { width_fallback() } else { legacy_width() } }\nlet FallbackMode = 1; // legacy in a comment\n";
    assert_eq!(counts_of(src).fallback_legacy, 4);
}

#[test]
fn test_modules_are_not_counted() {
    let src = "fn f(n: &str) -> bool { n == \"Widget\" }\n#[cfg(test)]\nmod tests {\n fn t(n: &str) -> bool { n == \"Gadget\" || legacy() }\n}\n";
    assert_eq!(
        counts_of(src),
        FileCounts {
            name_matches: 1,
            match_arm_names: 0,
            fallback_legacy: 0
        }
    );
    let with_attribute = src.replace("#[cfg(test)]\n", "#[cfg(test)]\n#[allow(dead_code)]\n");
    assert_eq!(counts_of(&with_attribute), counts_of(src));
}

// ---------------------------------------------------------------------------------------------
// The newer forms: each planted guess is one that the three counts above do not see
// ---------------------------------------------------------------------------------------------

/// `(section, row, count)` of a small source tree, with the three older counts left out.
fn forms_of(files: &[(&str, &str)]) -> Vec<(&'static str, String, u64)> {
    let files: Vec<SrcFile> = files
        .iter()
        .map(|(rel, raw)| SrcFile {
            rel: rel.to_string(),
            raw: raw.to_string(),
            code: strip_code(raw),
        })
        .collect();
    let ex = Exempt::new(Vec::new(), ["Some".to_string(), "Ok".to_string()]);
    for f in &files {
        assert_eq!(
            count_file(&f.raw, &f.code, &ex),
            FileCounts::default(),
            "{}: the older counts must miss a planted form",
            f.rel
        );
    }
    let measured = measure_files(&files, &Rules::without_tool_words(ex));
    measured
        .into_iter()
        .flat_map(|(s, rows)| rows.into_iter().map(move |(k, n)| (s, k, n)))
        .collect()
}

const PROBE: &str = "src/codegen/rust/probe.rs";

/// The planted source gives exactly these counts in one file of the Rust backend.
fn assert_forms(src: &str, expected: &[(&'static str, &str, u64)]) {
    let expected: Vec<(&str, String, u64)> = expected
        .iter()
        .map(|(s, table, n)| (*s, format!("{PROBE}{table}"), *n))
        .collect();
    assert_eq!(forms_of(&[(PROBE, src)]), expected, "\n{src}");
}

#[test]
fn names_in_a_matches_list_are_counted_at_any_depth() {
    assert_forms(
        r#"fn f(n: &str) -> bool { matches!(n, "len" | "count" | "capacity") }"#,
        &[("matches_list_names", "", 3)],
    );
    assert_forms(
        r#"fn f(n: Option<&str>) -> bool { matches!(n, Some("Vec" | "Map")) }"#,
        &[("matches_list_names", "", 2)],
    );
    assert_forms(
        r#"fn f(e: &E) -> bool { matches!(e, E::Call { name: "len", .. } | E::Path(["std_x", _])) }"#,
        &[("matches_list_names", "", 2)],
    );
    assert_forms(
        r#"fn f(n: T, k: u8) -> bool { matches!(n, ("len", _) if k > 1) }"#,
        &[("matches_list_names", "", 1)],
    );
    // the matched value, a guard's argument and a number are no names in the list
    assert_forms(
        r#"fn f(n: &T, k: &str) -> bool { matches!(n.field("len"), Some(_) if k.is("x1")) || matches!(k.len(), 0) }"#,
        &[],
    );
}

#[test]
fn names_inside_a_larger_pattern_are_counted() {
    let tuple = r#"
fn a(name: &str, i: usize) -> u8 {
    match (name, i) {
        ("insert", 0) => 1,
        ("get", 0) | ("peek", 1) => 2,
        (n, _) if n.len() > 3 => 3,
        _ => 0,
    }
}"#;
    assert_forms(tuple, &[("pattern_names", "", 3)]);
    assert_forms(
        r#"fn f(e: E) -> u8 { match e { E::Call { name: "len", args } => 1, E::Path(["io_x", _]) => 2, _ => 0 } }"#,
        &[("pattern_names", "", 2)],
    );
    assert_forms(
        r#"fn f(n: Option<&str>) { if let (Some("From"), 1) = (n, 1) { g() } }"#,
        &[("pattern_names", "", 1)],
    );
    assert_forms(
        r#"fn f(n: &str) { let ("Widget", _) = split(n) else { return }; while let Some(("Gadget", _)) = next() {} }"#,
        &[("pattern_names", "", 2)],
    );
    // only the last of several alternatives in wrappers was seen before
    let src = r#"fn f(c: Option<&str>) -> u8 { match c { Some("Alpha") | Some("Beta") if true => 1, _ => 0 } }"#;
    assert_eq!(counts_of(src).match_arm_names, 1);
    let file = SrcFile {
        rel: PROBE.to_string(),
        raw: src.to_string(),
        code: strip_code(src),
    };
    assert_eq!(
        measure_files(
            &[file],
            &Rules::without_tool_words(Exempt::new(["x".to_string()], ["Some".to_string()]))
        )["pattern_names"]
            .values()
            .sum::<u64>(),
        1
    );
    // results, arguments and blocks are no patterns
    assert_forms(
        r#"fn f(a: u8, c: bool) -> (T, u8) { match a { 1 => ("Alpha", 1), _ => { if c { g("Beta", 2) } else { g("Gamma", 3) } if c { h() } } } }"#,
        &[],
    );
}

#[test]
fn every_kind_of_name_list_has_its_own_row() {
    assert_forms(
        r#"const METHODS: &[&str] = &["push", "pop"];"#,
        &[("name_lists", "::METHODS", 2)],
    );
    assert_forms(
        r#"static ROWS: [(&str, Kind); 2] = [("push", Kind::Write), ("len", Kind::Read)];"#,
        &[("name_lists", "::ROWS", 2)],
    );
    assert_forms(
        r#"static SET: LazyLock<HashSet<&'static str>> = LazyLock::new(|| HashSet::from(["push", "pop"]));"#,
        &[("name_lists", "::SET", 2)],
    );
    assert_forms(
        r#"const WORDS: &str = "push pop insert"; fn f(n: &str) -> bool { WORDS.split(' ').any(|w| w == n) }"#,
        &[("name_lists", "::WORDS", 3)],
    );
    assert_forms(
        r#"fn f(n: &str) -> bool { ["push", "pop"].contains(&n) }"#,
        &[("name_lists", "::[inline]", 2)],
    );
    assert_forms(
        r#"fn f(n: &str) -> bool { vec!["push", "pop"].iter().any(|m| *m == n) }"#,
        &[("name_lists", "::[inline]", 2)],
    );
    assert_forms(
        r#"fn f(n: &str) -> bool { let known = ["push", "pop"]; known.contains(&n) }"#,
        &[("name_lists", "::known", 2)],
    );
    assert_forms(
        r#"fn f(n: &str) -> bool { for s in ["Vec<", "Map<"] { if n.starts_with(s) { return true; } } false }"#,
        &[("name_lists", "::[inline]", 2)],
    );
    assert_forms(
        r#"fn f() -> T { let mut t = T::new(); t.insert("push", 1); t.insert("pop".to_string(), 2); t }"#,
        &[("name_lists", "::t", 2)],
    );
    // text to write out, a list that a loop only hands on, codes of messages and bytes are no list of names to search
    assert_forms(
        r#"fn f(r: &mut R) { let out = vec!["Clone", "Debug"]; r.derive(out); for n in ["push", "pop"] { r.func(n, 1); } }"#,
        &[],
    );
    assert_forms(
        r#"const CODES: &[(&str, &str)] = &[("WJ0001", "proven"), ("E0308", "mismatch")]; const A: &[u8] = b"ABC";"#,
        &[],
    );
    assert_forms(
        r#"const HINT: &str = "write it out"; fn f(m: &M) -> &V { &m["key"] }"#,
        &[],
    );
}

#[test]
fn a_comparison_through_a_wrapper_a_constant_or_a_function_is_counted() {
    for guess in [
        r#"n.as_deref() == Some("Widget")"#,
        r#"Some("Widget") != n"#,
        r#""Widget".to_string() == n"#,
        r#"n == String::from("Widget")"#,
        r#"(a, b) == (1, "Widget")"#,
        r#"*n == *"Widget""#,
        r#"n.eq_ignore_ascii_case("Widget")"#,
        r#"n.trim_end_matches("Widget").is_empty()"#,
        r#"n.find("Widget").is_some()"#,
        r#"names.contains_key("Widget")"#,
    ] {
        assert_forms(
            &format!("fn f(n: &str) -> bool {{ {guess} }}"),
            &[("other_comparisons", "", 1)],
        );
    }
    assert_forms(
        r#"const WIDGET: &str = "Widget"; fn f(n: &str) -> bool { n == WIDGET || n.starts_with(names::WIDGET) }"#,
        &[("other_comparisons", "", 2)],
    );
    assert_forms(
        r#"fn is_call(e: &E, name: &str) -> bool { e.callee() == Some(name) } fn f(e: &E) -> bool { is_call(e, "Widget") }"#,
        &[("other_comparisons", "", 1)],
    );
    // a constant and a function of another file
    let files = [
        (
            "src/check/names.rs",
            r#"pub const WIDGET: &str = "Widget";"#,
        ),
        (
            PROBE,
            "fn f(n: &str) -> bool { n == crate::check::names::WIDGET }",
        ),
    ];
    assert_eq!(
        forms_of(&files),
        vec![("other_comparisons", PROBE.to_string(), 1)]
    );
    // a call that compares another parameter, one that only passes the text on, a constructor, an own constant of that name
    assert_forms(
        r#"fn is_at(name: &str, label: &str) -> bool { log(label); name == other() } fn f(n: &str) -> bool { is_at(n, "Widget") && g("Widget") }"#,
        &[],
    );
    assert_forms(
        r#"fn f(n: &str) -> Option<String> { let k = Kind::new("Widget"); Some("Widget".to_string()) }"#,
        &[],
    );
    let own = [
        (
            "src/check/names.rs",
            r#"pub const PREFIX: &str = "Widget";"#,
        ),
        (
            PROBE,
            r#"const PREFIX: &str = "a b"; fn f(n: &str) -> bool { n == PREFIX }"#,
        ),
    ];
    assert_eq!(forms_of(&own), vec![]);
}

#[test]
fn a_call_of_a_shared_name_test_is_counted_where_it_is_made() {
    let src = "fn f(t: &Type, n: &str) -> bool { is_map_type_name(n) || type_classification::is_set_type_name(n) || t.builtin_container().is_some() }";
    assert_forms(src, &[("name_test_calls", "", 3)]);
    // its definition is not a call
    assert_forms(
        "pub fn is_map_type_name(name: &str) -> bool { lookup(name) }",
        &[],
    );
}

#[test]
fn searches_of_generated_rust_text_are_counted_in_the_rust_backend_only() {
    let searches = r#"fn f(s: &str) -> bool { s.ends_with(".take()") || s.starts_with('&') || s.contains(" as usize") || s == "String::new()" || s.trim_end_matches(".clone()").is_empty() }"#;
    assert_forms(searches, &[("rust_text_searches", "", 5)]);
    assert_eq!(forms_of(&[("src/codegen/go/probe.rs", searches)]), vec![]);
    // text that spells a name is a name match there too, and counts once
    let names = r#"fn f(s: &str) -> bool { s.contains("String::from(") || s.ends_with("_usize") }"#;
    assert_eq!(counts_of(names).name_matches, 2);
    let file = SrcFile {
        rel: PROBE.to_string(),
        raw: names.to_string(),
        code: strip_code(names),
    };
    let rules = Rules::without_tool_words(Exempt::new(Vec::new(), Vec::new()));
    let measured = measure_files(&[file], &rules);
    assert_eq!(measured.values().map(total).sum::<u64>(), 2);
    // separators, blanks and text that is written are not searches for a piece of Rust
    assert_forms(
        r#"fn f(s: &str, out: &mut String) { out.push_str(".clone()"); s.rsplit("::"); s.split('<'); s.contains("\n"); s.split(','); }"#,
        &[],
    );
}

#[test]
fn a_file_is_left_out_because_it_is_declared_a_test_not_because_of_its_name() {
    let guess = r#"fn f(n: &str) -> bool { matches!(n, "Widget") }"#;
    let parent = "#[cfg(test)]\nmod probe_tests;\n#[cfg(test)]\n#[path = \"odd.rs\"]\npub(crate) mod named;\nmod real_test;\n";
    let files = [
        ("src/ir/mod.rs", parent),
        ("src/ir/probe_tests.rs", guess),
        ("src/ir/probe_tests/deeper.rs", guess),
        ("src/ir/odd.rs", guess),
        ("src/ir/real_test.rs", guess),
    ];
    assert_eq!(
        forms_of(&files),
        vec![("matches_list_names", "src/ir/real_test.rs".to_string(), 1)]
    );
}

#[test]
fn a_file_outside_the_counted_directories_has_one_row_for_every_form() {
    let src = r#"const M: &[&str] = &["push", "pop"]; fn f(n: &str) -> bool { matches!(n, "Widget") || M.contains(&n) }"#;
    assert_eq!(
        forms_of(&[("src/check/probe.rs", src)]),
        vec![(ELSEWHERE, "src/check/probe.rs".to_string(), 3)]
    );
}

/// A table is left out as generated only while a test really writes it.
#[test]
fn generated_tables_are_written_by_the_test_they_name() {
    for (file, test) in GENERATED_TABLES {
        let table = std::fs::read_to_string(root().join(file)).expect("the generated table");
        let writer = std::fs::read_to_string(root().join(test)).expect("the test that writes it");
        assert!(
            table.starts_with(&format!("//! GENERATED by {test}")),
            "{file} does not say that {test} writes it"
        );
        assert!(writer.contains(file), "{test} does not write {file}");
    }
}

// ---------------------------------------------------------------------------------------------
// Ratchet
// ---------------------------------------------------------------------------------------------

fn assert_no_regression(section: &str) {
    let allow = load_allowlist();
    let measured = &measure()[section];
    let diff = compare(measured, &allow.section(section));
    assert!(
        diff.regressions.is_empty(),
        "[{section}] heuristic surface grew. Decide from a declaration, a parsed type or a solver fact \
         instead of matching a name (see {BURNDOWN_PATH}, 'Heuristic surface').\n{}\nThe sites of those rows:\n{}",
        format_diff("regression", &diff.regressions),
        site_lines(|s| s.section == section && diff.regressions.iter().any(|(k, _, _)| *k == s.row))
    );
    let tree = scratch::Scratch::new("ratchet-heur-base");
    let v = ratchet::check_against_base(
        &format!("heuristic [{section}]"),
        &root(),
        ratchet::Ceiling {
            rel: ALLOWLIST_PATH,
            format: ratchet::Format::Toml,
            section: Some(section),
        },
        &["src"],
        tree.path(),
        measured,
        &|r| measure_base(r)[section].clone(),
    );
    assert!(
        v.is_empty(),
        "[{section}] heuristic surface rose above the merge-base (add `# ratchet-raise <value>: <reason>` above the row to raise on purpose):\n{}",
        v.join("\n")
    );
}

/// The sites of this checkout that `wanted` keeps, one line each.
fn site_lines(wanted: impl Fn(&Site) -> bool) -> String {
    let all = sites(
        &arch_scan::load_src_files(&root()),
        &rules(&load_allowlist()),
    );
    all.iter()
        .filter(|s| wanted(s))
        .map(|s| format!("  {}\t{}:{}\t{:?}\n", s.section, s.row, s.line, s.text))
        .collect()
}

/// Prints every site under the path in `WJ_HEURISTIC_SITES`, and the totals. Never fails.
#[test]
fn report_sites() {
    if let Ok(under) = std::env::var("WJ_HEURISTIC_SITES") {
        println!("{}", site_lines(|s| s.row.starts_with(&under)));
    }
    for section in all_sections() {
        println!("{section}: {}", total(&measure()[section]));
    }
}

/// A ceiling above reality is a note, never a failure; `scripts/ratchet-tighten.sh` lowers it.
fn note_can_tighten(section: &str) {
    let allow = load_allowlist();
    let diff = compare(&measure()[section], &allow.section(section));
    ratchet::note_can_tighten(&format!("heuristic [{section}]"), &diff.stale);
}

#[test]
fn name_matches_do_not_grow() {
    assert_no_regression("name_matches");
}

#[test]
fn name_matches_can_tighten() {
    note_can_tighten("name_matches");
}

#[test]
fn match_arm_names_do_not_grow() {
    assert_no_regression("match_arm_names");
}

#[test]
fn match_arm_names_can_tighten() {
    note_can_tighten("match_arm_names");
}

#[test]
fn fallback_legacy_paths_do_not_grow() {
    assert_no_regression("fallback_legacy");
}

#[test]
fn fallback_legacy_can_tighten() {
    note_can_tighten("fallback_legacy");
}

macro_rules! ratchet_tests {
    ($($grow:ident $tighten:ident $section:expr;)*) => {$(
        #[test]
        fn $grow() {
            assert_no_regression($section);
        }

        #[test]
        fn $tighten() {
            note_can_tighten($section);
        }
    )*};
}

ratchet_tests! {
    matches_list_names_do_not_grow matches_list_names_can_tighten "matches_list_names";
    pattern_names_do_not_grow pattern_names_can_tighten "pattern_names";
    name_lists_do_not_grow name_lists_can_tighten "name_lists";
    other_comparisons_do_not_grow other_comparisons_can_tighten "other_comparisons";
    name_test_calls_do_not_grow name_test_calls_can_tighten "name_test_calls";
    rust_text_searches_do_not_grow rust_text_searches_can_tighten "rust_text_searches";
    guesses_elsewhere_do_not_grow guesses_elsewhere_can_tighten ELSEWHERE;
    tool_words_do_not_grow tool_words_can_tighten TOOL_WORDS;
}

/// Appends `src` to the file `rel` of `files`.
fn append(files: &mut [SrcFile], rel: &str, src: &str) {
    let target = files
        .iter_mut()
        .find(|f| f.rel == rel)
        .unwrap_or_else(|| panic!("{rel} is in the scan"));
    target.raw.push_str(src);
    target.code = strip_code(&target.raw);
}

/// The rows of every section that a change of the sources makes larger than in this checkout.
fn regressions(files: &[SrcFile]) -> Vec<(&'static str, String)> {
    let after = measure_files(files, &rules(&load_allowlist()));
    let grown = |s: &'static str| {
        compare(&after[s], &measure()[s])
            .regressions
            .into_iter()
            .map(move |(k, _, _)| (s, k))
    };
    all_sections().flat_map(grown).collect()
}

/// Mutation check: a planted guess of each form in a real file makes its section fail and name the file. The unchanged
/// measurement is the ceiling here, so slack in the committed ceiling cannot hide the plant.
#[test]
fn gate_fails_when_a_name_guess_is_added() {
    let (backend, interpreter, outside) = (
        "src/codegen/rust/types.rs",
        "src/interpreter/value.rs",
        "src/type_registry.rs",
    );
    // two files with tool words: a name that has no row is a guess there too, and so is one more use of a word with a row
    let (host, cfg) = (
        "src/cli/crate_host_pkg/mod.rs",
        "src/package/rust_surface_gen/cfg.rs",
    );
    let plants: [(&str, &str, &str); 13] = [
        (
            "name_matches",
            backend,
            r#"fn p(n: &str) -> bool { n.starts_with("WidgetPanel") }"#,
        ),
        (
            "match_arm_names",
            backend,
            r#"fn p(n: &str) -> u8 { match n { "GadgetPanel" => 1, _ => 0 } }"#,
        ),
        (
            "fallback_legacy",
            backend,
            "fn p() -> u8 { probe_fallback() }",
        ),
        (
            "matches_list_names",
            backend,
            r#"fn p(n: &str) -> bool { matches!(n, "WidgetPanel" | "GadgetPanel") }"#,
        ),
        (
            "matches_list_names",
            interpreter,
            r#"fn p(n: &str) -> bool { matches!(n, "WidgetPanel") }"#,
        ),
        (
            "pattern_names",
            backend,
            r#"fn p(n: &str) -> u8 { match (n, 0) { ("WidgetPanel", 0) => 1, _ => 0 } }"#,
        ),
        (
            "name_lists",
            backend,
            r#"const PANELS: &[&str] = &["WidgetPanel", "GadgetPanel"];"#,
        ),
        (
            "other_comparisons",
            backend,
            r#"fn p(n: Option<&str>) -> bool { n == Some("WidgetPanel") }"#,
        ),
        (
            "name_test_calls",
            backend,
            "fn p(n: &str) -> bool { is_map_type_name(n) }",
        ),
        (
            "rust_text_searches",
            backend,
            r#"fn p(s: &str) -> bool { s.ends_with(".take()") }"#,
        ),
        (
            ELSEWHERE,
            outside,
            r#"fn p(n: &str) -> bool { n == "WidgetPanel" }"#,
        ),
        (
            ELSEWHERE,
            host,
            r#"fn p(n: &str) -> bool { n == "WidgetPanel" }"#,
        ),
        (
            TOOL_WORDS,
            cfg,
            r#"fn p(n: &str) -> bool { n == "target_os" }"#,
        ),
    ];
    let mut files = arch_scan::load_src_files(&root());
    for (_, rel, src) in plants {
        append(&mut files, rel, &format!("\n{src}\n"));
    }
    let mut expected: Vec<(&str, String)> = plants
        .iter()
        .map(|(section, rel, _)| {
            (
                *section,
                match *section {
                    "name_lists" => format!("{rel}::PANELS"),
                    TOOL_WORDS => format!("{rel}::target_os"),
                    _ => rel.to_string(),
                },
            )
        })
        .collect();
    let mut found = regressions(&files);
    expected.sort();
    found.sort();
    assert_eq!(
        found, expected,
        "each planted guess fails its own section, and only there"
    );
}

/// One name more in a table that is already listed fails that table's row.
#[test]
fn gate_fails_when_a_name_table_gets_longer() {
    let rel = "src/stdlib_surface/known_methods.rs";
    let mut files = arch_scan::load_src_files(&root());
    let target = files.iter_mut().find(|f| f.rel == rel).expect("the table");
    target.raw = target
        .raw
        .replacen("&[\n", "&[\n    \"probe_method\",\n", 1);
    target.code = strip_code(&target.raw);
    assert_eq!(
        regressions(&files),
        vec![("name_lists", format!("{rel}::KNOWN_METHODS"))]
    );
}

/// Moving a guess out of the counted directories lowers one section and fails another: the count cannot be moved away.
#[test]
fn gate_fails_when_a_guess_moves_out_of_the_counted_directories() {
    let (from, to) = (PROBE, "src/type_registry.rs");
    let guess = "\nfn p(n: &str) -> bool { n == \"WidgetPanel\" }\n";
    let rules = rules(&load_allowlist());
    let mut files = arch_scan::load_src_files(&root());
    files.push(SrcFile {
        rel: from.to_string(),
        raw: guess.to_string(),
        code: strip_code(guess),
    });
    let before = measure_files(&files, &rules);
    files.pop();
    append(&mut files, to, guess);
    let after = measure_files(&files, &rules);
    let moved = compare(&after["name_matches"], &before["name_matches"]);
    assert!(
        moved.regressions.is_empty() && moved.stale.iter().any(|(k, _, _)| k == from),
        "the counted directories lose the guess"
    );
    let elsewhere = compare(&after[ELSEWHERE], &before[ELSEWHERE]);
    assert!(
        matches!(elsewhere.regressions.as_slice(), [(k, _, _)] if k == to),
        "the file that got the guess fails: {elsewhere:?}"
    );
}

/// A source tree with each form, what looks like it, a test module, and names shared between files.
const PLANTED_TREE: &[(&str, &str)] = &[
    (
        "src/codegen/rust/probe.rs",
        r##"
use crate::check::names::{is_call, WIDGET};
const METHODS: &[&str] = &["push_it", "pop_it", "self"];
static ROWS: [(&str, &[&str]); 2] = [("A_row", &["b_row"]), ("c_row", &[])];
const WORDS: &str = "push_it pop_it insert_it";
const CODES: &[&str] = &["WJ0001", "E0308"];
const BYTES: &[u8] = b"ABC";
fn f(n: &str, o: Option<&str>, e: &E) -> bool {
    let q = '"';
    if let (Some("From_it"), 1) = (o, 1) { return true; }
    let known = ["push_it", "pop_it"];
    for s in ["Vec<", "Map<"] { if n.starts_with(s) { return known.contains(&n); } }
    for r in ["one_it", "two_it"] { register(r, 1); }
    let mut table = T::new();
    table.insert("push_it".to_string(), 1);
    match (n, 0) { ("insert_it", 0) | ("remove_it", 1) => {} (_, 2) if n == WIDGET => {} _ => {} }
    match o { Some("Alpha") | Some("Beta") if q == 'x' => {} Some(_) => {} None => {} }
    match e { E::Call { name: "len_it", .. } => {} _ => { if n.is_empty() { g("Gamma", 1) } else { g("Delta", 2) } if q == '&' {} } }
    matches!(o, Some("Vec_it" | "Map_it")) || matches!(n.at("not_it"), Kind::A if n.has("nor_it"))
        || o == Some("Widget") || (n, 1) == ("Widget", 1) || "Widget".to_string() == n || n.trim_end_matches("_it").is_empty()
        || is_call(e, "Widget") || is_call("Widget", n) || n == "Gadget" || is_map_type_name(n) || e.ty.builtin_container().is_some()
        || n.ends_with(".take()") || n.starts_with('&') || n == "String::new()" || n.contains(" as usize") || n.contains("String::from(")
        || n.rsplit("::").next().is_some() || n.split('<').next().is_some() || n.contains(r#""quoted""#) || WORDS.split(' ').any(|w| w == n)
}
fn fallback_width() -> u8 { 0 } // legacy
#[cfg(test)]
#[allow(dead_code)]
mod tests { fn t(n: &str) -> bool { matches!(n, "Widget") } }
"##,
    ),
    (
        "src/check/names.rs",
        r#"pub const WIDGET: &str = "Widget"; pub fn is_call(e: &E, name: &str) -> bool { e.callee() == Some(name) } fn g(n: &str) -> bool { matches!(n, "Widget") }"#,
    ),
    (
        "src/interpreter/mod.rs",
        "#[cfg(test)]\nmod probe_tests;\n#[cfg(test)]\n#[path = \"odd.rs\"]\npub(crate) mod named;\nmod property_test;\nfn f(m: &str) -> u8 { match m { \"len_it\" => 1, _ => 0 } }\n",
    ),
    // the allow-list has a `tool_words` row for `gen` in this file and none for `Widget`
    ("src/cli/dep_gens.rs", r#"fn f(n: &str) -> bool { n == "gen" || matches!(n, "gen" | "Widget") }"#),
    ("src/interpreter/probe_tests.rs", r#"fn f(n: &str) -> bool { n == "Widget" }"#),
    ("src/interpreter/odd.rs", r#"fn f(n: &str) -> bool { n == "Widget" }"#),
    ("src/interpreter/property_test.rs", r#"fn f(n: &str) -> bool { n == "Widget" || n.ends_with(".clone()") }"#),
];

/// `interp_results.wj heuristics` is this scan written in Windjammer: over one planted tree both give the same rows.
#[cfg(unix)] // the script runs `sh`, `find` and `cat`
#[test]
fn the_windjammer_port_counts_the_same_rows() {
    let tree = scratch::Scratch::new("heur-port");
    let mut files = Vec::new();
    for (rel, raw) in PLANTED_TREE {
        let path = tree.path().join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, raw).unwrap();
        files.push(SrcFile {
            rel: rel.to_string(),
            raw: raw.to_string(),
            code: strip_code(raw),
        });
    }
    let measured = measure_files(&files, &rules(&load_allowlist()));
    for section in all_sections() {
        assert!(
            !measured[section].is_empty(),
            "the planted tree has no `{section}`"
        );
    }
    let mut expected: Vec<String> = measured
        .iter()
        .flat_map(|(s, rows)| rows.iter().map(move |(k, n)| format!("{s}\t{k}\t{n}")))
        .collect();
    let out = std::process::Command::new(WJ)
        .args([
            "run",
            "--interpret",
            "scripts/results/interp_results.wj",
            "--",
            "heuristics",
            "--counts",
            "--root",
        ])
        .arg(tree.path())
        .current_dir(root())
        .output()
        .expect("run the script");
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{text}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let mut ported: Vec<String> = text.lines().map(str::to_string).collect();
    expected.sort();
    ported.sort();
    assert_eq!(ported, expected);
}

/// Every documented convention names a doc that mentions it.
#[test]
fn conventions_are_documented() {
    for (name, doc) in &load_allowlist().conventions {
        let text = std::fs::read_to_string(root().join(doc)).unwrap_or_default();
        assert!(
            text.contains(&format!("`{name}`")),
            "convention `{name}` is not documented in {doc}"
        );
    }
}

/// Every tool word says above its row who defines it.
#[test]
fn a_tool_word_says_who_defines_it() {
    let text = std::fs::read_to_string(root().join(ALLOWLIST_PATH)).expect("the allow-list");
    let missing = tool_words_without_an_owner(&text);
    assert!(
        missing.is_empty(),
        "[{TOOL_WORDS}] `# ratchet-raise <n>: <owner>` goes above each row, with an owner of {TOOL_WORD_OWNERS:?}; \
         a name that no tool defines is a guess and belongs in no row here: {missing:?}"
    );
    let planted = text.replace(
        &format!("[{TOOL_WORDS}]\n"),
        &format!("[{TOOL_WORDS}]\n\n# ratchet-raise 1: a type name\n\"src/a.rs::Widget\" = 1\n"),
    );
    assert_eq!(tool_words_without_an_owner(&planted), ["src/a.rs::Widget"]);
}

/// The rows of `[tool_words]` whose comment does not start with one of [`TOOL_WORD_OWNERS`].
fn tool_words_without_an_owner(allowlist: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut inside = false;
    let mut reason = "";
    for line in allowlist.lines() {
        if let Some(section) = line.strip_prefix('[') {
            inside = section.trim_end_matches(']') == TOOL_WORDS;
        } else if let Some(marker) = line.strip_prefix("# ratchet-raise ") {
            reason = marker.split_once(": ").map_or("", |(_, r)| r);
        } else if let Some((row, _)) = line.strip_prefix('"').and_then(|l| l.split_once('"')) {
            if inside && !TOOL_WORD_OWNERS.iter().any(|o| reason.starts_with(o)) {
                out.push(row.to_string());
            }
            reason = "";
        }
    }
    out
}

/// The burndown doc publishes the same totals as the allow-list.
#[test]
fn burndown_publishes_current_totals() {
    let allow = load_allowlist();
    let doc = std::fs::read_to_string(root().join(BURNDOWN_PATH)).expect("burndown doc");
    let line = published_totals_line(&allow);
    assert!(
        doc.contains(&line),
        "{BURNDOWN_PATH} must contain the current totals:\n{line}"
    );
}

fn published_totals_line(a: &Allowlist) -> String {
    let rows: Vec<(&str, u64)> = SECTIONS
        .iter()
        .map(|(s, published)| (*published, total(&a.section(s))))
        .collect();
    let list: Vec<String> = rows
        .iter()
        .map(|(published, n)| format!("`{published}` {n}"))
        .collect();
    let sum: u64 = rows.iter().map(|(_, n)| n).sum();
    format!(
        "{} (total {sum}); `H-ELSEWHERE` {}; `H-TOOL-WORDS` {}",
        list.join(", "),
        total(&a.section(ELSEWHERE)),
        total(&a.section(TOOL_WORDS))
    )
}

// ---------------------------------------------------------------------------------------------
// Lowering the ceilings (ignored; never raises a number)
// ---------------------------------------------------------------------------------------------

/// The allow-list with every row lowered to its measurement and the rows at zero deleted. Everything else, the comments and
/// the raise markers included, stays as it is, so two changes that lower different rows merge without a conflict.
fn tightened(text: &str, measured: &BTreeMap<&'static str, Counts>) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut section = "";
    let mut row_start = 0; // where the comments above the next row begin in `out`
    for line in text.lines() {
        let row = line
            .strip_prefix('"')
            .and_then(|l| l.split_once("\" = "))
            .and_then(|(k, n)| Some((k, n.parse::<u64>().ok()?)));
        match (row, measured.get(section)) {
            (Some((key, ceiling)), Some(rows)) => {
                let now = rows.get(key).copied().unwrap_or(0).min(ceiling);
                if now == 0 {
                    out.truncate(row_start); // with its marker and the blank line above
                } else {
                    out.push(format!("\"{key}\" = {now}"));
                }
                row_start = out.len();
            }
            _ => {
                out.push(line.to_string());
                if line.starts_with('[') {
                    section = line.trim_matches(['[', ']']);
                    row_start = out.len();
                }
            }
        }
    }
    out.join("\n") + "\n"
}

#[test]
fn tightening_lowers_and_deletes_rows_and_keeps_the_rest() {
    let text = "# head\n\n[conventions]\n\n\"Ok\" = \"doc.md\"\n\n[name_lists]\n\n# ratchet-raise 3: why\n\"a.rs::A\" = 3\n\n# ratchet-raise 2: why\n\"b.rs::B\" = 2\n\n\"c.rs::C\" = 5\n\n[elsewhere]\n\n\"d.rs\" = 1\n";
    let counts = |rows: &[(&str, u64)]| {
        rows.iter()
            .map(|(k, n)| (k.to_string(), *n))
            .collect::<Counts>()
    };
    // B is gone, C fell, A and `d.rs` grew: a growing row keeps its ceiling
    let measured = BTreeMap::from([
        ("name_lists", counts(&[("a.rs::A", 4), ("c.rs::C", 1)])),
        (ELSEWHERE, counts(&[("d.rs", 2)])),
    ]);
    let expected = text
        .replace("\n# ratchet-raise 2: why\n\"b.rs::B\" = 2\n", "")
        .replace("\"c.rs::C\" = 5", "\"c.rs::C\" = 1");
    assert_eq!(tightened(text, &measured), expected);
}

#[test]
#[ignore = "writes docs/heuristic-allowlist.toml"]
fn regenerate_heuristic_baseline() {
    let path = root().join(ALLOWLIST_PATH);
    let old = std::fs::read_to_string(&path).expect("the allow-list");
    std::fs::write(&path, tightened(&old, measure())).unwrap();
    let new = load_allowlist();
    println!("{}", published_totals_line(&new));
    for section in all_sections() {
        let diff = compare(&measure()[section], &new.section(section));
        assert!(
            diff.regressions.is_empty(),
            "[{section}] refusing to raise a ceiling:\n{}",
            format_diff("regression", &diff.regressions)
        );
    }
}
