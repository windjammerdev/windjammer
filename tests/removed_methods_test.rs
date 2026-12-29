//! The std methods ADR-0039 removed are refused by the front end, on every target and with what to write instead.
//!
//! Source of truth: the `methods` of the `removed` rows of docs/std_surface.toml (`stdlib_surface::removed_methods`).
//!
//! * no engine still has one: no declaration of the surface and no builtin of the interpreter (the general rule, "every
//!   builtin is declared", is gate G4 of tests/std_lowering_table_test.rs);
//! * `wj check`, `wj run`, `wj build` (Rust, JavaScript, Go) and `wj test` refuse each of them (WJ0015) and quote its row;
//! * the fix a row gives applies, type-checks and prints the same, interpreted and compiled;
//! * a method of that name that a program or a dependency declares is not a std method, and stays legal.

use std::collections::BTreeSet;
use std::path::Path;
use std::process::{Command, Output};
use windjammer::interpreter::builtins::{Kind, Registry};
use windjammer::stdlib_surface::removed_methods::{RemovedMethod, RemovedMethods};
use windjammer::typing::core_surface::CoreSurface;

fn wj(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_wj"))
        .args(args)
        .current_dir(dir)
        .env("WJ_NO_STALE_WARN", "1")
        .output()
        .expect("run wj")
}

fn removed() -> &'static RemovedMethods {
    static ROWS: std::sync::OnceLock<RemovedMethods> = std::sync::OnceLock::new();
    ROWS.get_or_init(RemovedMethods::load)
}

fn text(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

fn program(src: &str) -> tempfile::TempDir {
    let dir = tempfile::TempDir::new().expect("a temporary directory");
    std::fs::write(dir.path().join("main.wj"), src).expect("write main.wj");
    dir
}

/// The surface types of each receiver kind of the interpreter: one builtin serves every type of its kind.
const KINDS: &[(Kind, &[&str])] = &[
    (Kind::Str, &["String"]),
    (Kind::Char, &["Char"]),
    (Kind::Option, &["Option"]),
    (Kind::Result, &["Result"]),
    (Kind::Vec, &["Vec", "VecDeque"]),
    (Kind::Map, &["HashMap", "BTreeMap"]),
    (Kind::Set, &["HashSet", "BTreeSet"]),
    (Kind::Iter, &["Iterator"]),
];

/// The `(type, method)` pairs of the canonical rows of docs/std_surface.toml.
fn canonical() -> BTreeSet<(String, String)> {
    #[derive(serde::Deserialize)]
    struct Row {
        #[serde(rename = "type")]
        on: Option<String>,
        name: String,
    }
    #[derive(serde::Deserialize)]
    struct Surface {
        methods: Vec<Row>,
    }
    let surface: Surface =
        toml::from_str(include_str!("../docs/std_surface.toml")).expect("docs/std_surface.toml");
    surface
        .methods
        .into_iter()
        .filter_map(|r| Some((r.on?, r.name)))
        .collect()
}

/// The type a program declares for a receiver of each surface type a row names.
fn written_type(on: &str) -> &'static str {
    match on {
        "String" => "string",
        "Char" => "char",
        "Option" => "Option<int>",
        "Result" => "Result<int, string>",
        "Vec" => "Vec<int>",
        "HashMap" => "HashMap<string, int>",
        "BTreeMap" => "BTreeMap<string, int>",
        "HashSet" => "HashSet<int>",
        other => panic!("a row names the type `{other}`: give it a written type here"),
    }
}

#[test]
fn no_engine_has_a_removed_method() {
    let core = CoreSurface::parse_sources(
        include_str!("../std/rust_core.wji"),
        include_str!("../std/enumerable.wji"),
    );
    let registry = Registry::standard();
    let canonical = canonical();
    let mut bad = Vec::new();
    for m in removed().all() {
        let Some((kind, sharing)) = KINDS
            .iter()
            .find(|(_, types)| types.contains(&m.on.as_str()))
        else {
            bad.push(format!(
                "{}::{}: `{}` is no surface type",
                m.on, m.name, m.on
            ));
            continue;
        };
        if core.declared(&m.on, &m.name).is_some() {
            bad.push(format!(
                "{}::{}: removed, but std/rust_core.wji declares it",
                m.on, m.name
            ));
        }
        // `BTreeSet` keeps the `first` that `HashSet` lost, and one builtin serves both: the front end tells them apart
        let kept_beside = sharing
            .iter()
            .any(|t| canonical.contains(&(t.to_string(), m.name.clone())));
        if !kept_beside && registry.methods_of(*kind).iter().any(|(n, _)| *n == m.name) {
            bad.push(format!(
                "{}::{}: removed, but the interpreter registers it",
                m.on, m.name
            ));
        }
    }
    let ids: BTreeSet<_> = removed().all().iter().map(|m| (&m.on, &m.name)).collect();
    assert_eq!(ids.len(), removed().all().len(), "a method is listed twice");
    assert!(bad.is_empty(), "removed std methods:\n{}", bad.join("\n"));
}

/// The methods a row's `form` (the text of ADR-0039) writes as `.name(`.
fn names_in(form: &str) -> BTreeSet<String> {
    form.split('.')
        .skip(1)
        .filter_map(|rest| rest.split_once('('))
        .map(|(name, _)| name)
        .filter(|n| n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
        .map(str::to_string)
        .collect()
}

/// Rows whose `methods` and `form` disagree: a listed method the form does not write, or one the form writes that is not
/// listed though no engine has it for the row's types (it would then be refused without its replacement).
fn rows_that_miss_a_method(rows: &str) -> Vec<String> {
    #[derive(serde::Deserialize)]
    struct Row {
        id: String,
        form: String,
        #[serde(default)]
        methods: Vec<RemovedMethod>,
    }
    #[derive(serde::Deserialize)]
    struct Rows {
        removed: Vec<Row>,
    }
    let rows: Rows = toml::from_str(rows).expect("the removed rows");
    let core = CoreSurface::parse_sources(
        include_str!("../std/rust_core.wji"),
        include_str!("../std/enumerable.wji"),
    );
    let registry = Registry::standard();
    let mut bad = Vec::new();
    for row in rows.removed.iter().filter(|r| !r.methods.is_empty()) {
        let written = names_in(&row.form);
        let listed: BTreeSet<String> = row.methods.iter().map(|m| m.name.clone()).collect();
        let types: BTreeSet<&str> = row.methods.iter().map(|m| m.on.as_str()).collect();
        let still_there = |name: &str| {
            types.iter().any(|t| {
                let kind = KINDS.iter().find(|(_, ts)| ts.contains(t)).map(|(k, _)| *k);
                core.declared(t, name).is_some()
                    || kind.is_some_and(|k| registry.methods_of(k).iter().any(|(n, _)| *n == name))
            })
        };
        for name in listed.difference(&written) {
            bad.push(format!("{}: `{name}` is not in `{}`", row.id, row.form));
        }
        for name in written.difference(&listed).filter(|n| !still_there(n)) {
            bad.push(format!(
                "{}: `.{name}` is gone, but not in `methods`",
                row.id
            ));
        }
    }
    bad
}

#[test]
fn a_row_lists_the_methods_its_form_writes() {
    let surface = include_str!("../docs/std_surface.toml");
    let rows = &surface[surface.find("\nremoved = [").expect("the removed rows")..];
    assert_eq!(rows_that_miss_a_method(rows), Vec::<String>::new());
    // a method that falls out of its row, and one that is misspelled
    let gone = rows.replacen("name = \"xor\"", "name = \"and\"", 1);
    assert_eq!(rows_that_miss_a_method(&gone).len(), 1, "a dropped method");
    let misspelled = rows.replacen("name = \"xor\"", "name = \"xorr\"", 1);
    assert_eq!(
        rows_that_miss_a_method(&misspelled).len(),
        2,
        "a misspelled method"
    );
}

/// One function per row, which calls the removed method on a receiver of its type.
fn calls_of_every_row() -> String {
    let mut src = String::from("use std::collections::{HashMap, BTreeMap, HashSet}\n\n");
    for (i, m) in removed().all().iter().enumerate() {
        let receiver = if m.on == "Iterator" {
            "xs.iter()"
        } else {
            "xs"
        };
        let ty = if m.on == "Iterator" {
            "Vec<int>"
        } else {
            written_type(&m.on)
        };
        src.push_str(&format!(
            "fn call_{i}(xs: {ty}) {{\n    let _ = {receiver}.{}(1)\n}}\n\n",
            m.name
        ));
    }
    src.push_str("fn main() {}\n");
    src
}

fn missing_refusals(out: &str) -> Vec<String> {
    let refused = |m: &RemovedMethod| {
        out.contains(&format!("error[WJ0015]: {}", m.message()))
            && out.contains(&format!("help: {}", m.help()))
    };
    removed()
        .all()
        .iter()
        .filter(|m| !refused(m))
        .map(|m| format!("{}::{}", m.on, m.name))
        .collect()
}

#[test]
fn every_command_refuses_every_removed_method_with_its_row() {
    let dir = program(&calls_of_every_row());
    for args in [
        &["check", "main.wj"][..],
        &["run", "--interpret", "main.wj"],
        &["build", "main.wj"],
        &["build", "--target", "javascript", "main.wj"],
        &["build", "--target", "go", "main.wj"],
    ] {
        let o = wj(dir.path(), args);
        let out = text(&o);
        assert!(!o.status.success(), "wj {args:?} accepted removed methods");
        let missing = missing_refusals(&out);
        assert!(
            missing.is_empty(),
            "wj {args:?} does not refuse {missing:?}:\n{out}"
        );
    }
}

#[test]
fn the_refusal_scan_sees_a_missing_row() {
    // the gate's own oracle: an output without one of the refusals is reported
    let all: Vec<String> = removed()
        .all()
        .iter()
        .map(|m| format!("error[WJ0015]: {}\n  = help: {}", m.message(), m.help()))
        .collect();
    assert!(missing_refusals(&all.join("\n")).is_empty());
    assert_eq!(missing_refusals(&all[1..].join("\n")).len(), 1);
    assert_eq!(
        missing_refusals(&all.join("\n").replace("WJ0015", "WJ0001")).len(),
        all.len()
    );
}

#[test]
fn wj_test_refuses_a_removed_method() {
    let dir = program("fn first(s: string) -> string { s[0..1] }\n");
    std::fs::write(
        dir.path().join("first_test.wj"),
        "@test\nfn t() {\n    assert_eq(\"abc\".substring(0, 1), \"a\")\n}\n",
    )
    .expect("write the test");
    let o = wj(dir.path(), &["test", "first_test.wj"]);
    let out = text(&o);
    assert!(
        !o.status.success()
            && out.contains("WJ0015")
            && out.contains("`string` has no method `substring`"),
        "{out}"
    );
}

/// The body of a function that prints with the old spelling of each row that has a fix, and what it prints.
const WITH_A_FIX: &[(&str, &str, &str, &str)] = &[
    ("Iterator", "find_map", "let xs = [1, 2, 3]\n    println(\"${xs.iter().find_map(|x| if x > 1 { Some(x * 10) } else { None }):?}\")", "Some(20)"),
    ("String", "as_bytes", "let s = \"h\u{e9}\"\n    let b = s.as_bytes()\n    println(\"${b.len()} ${b[0]}\")", "3 104"),
    ("String", "into_bytes", "let b: Vec<u8> = \"ab\".into_bytes()\n    println(\"${b[1]}\")", "98"),
    ("String", "substring", "let s = \"abcdef\"\n    let n = 2\n    println(s.substring(n, n + 2) + s.substring(4, s.len()))", "cdef"),
    ("String", "char_count", "let s = \"h\u{e9}\"\n    println(\"${s.char_count()}\")", "2"),
    ("Char", "len_utf8", "let c = '\u{e9}'\n    println(\"${c.len_utf8()}\")", "2"),
    ("Vec", "sort_unstable", "let mut xs = [3, 1, 2]\n    xs.sort_unstable()\n    println(\"${xs:?}\")", "[1, 2, 3]"),
    ("Vec", "sort_unstable_by", "let mut xs = [3, 1, 2]\n    xs.sort_unstable_by(|a, b| b.cmp(a))\n    println(\"${xs:?}\")", "[3, 2, 1]"),
    ("Vec", "sort_unstable_by_key", "let mut xs = [3, 1, 2]\n    xs.sort_unstable_by_key(|x| 0 - x)\n    println(\"${xs:?}\")", "[3, 2, 1]"),
    ("HashMap", "into_keys", "let m = HashMap.from([(\"a\", 1)])\n    for k in m.into_keys() {\n        println(k)\n    }", "a"),
    ("BTreeMap", "into_keys", "let m = BTreeMap.from([(\"b\", 1)])\n    for k in m.into_keys() {\n        println(k)\n    }", "b"),
    ("HashMap", "into_values", "let m = HashMap.from([(\"a\", 7)])\n    for v in m.into_values() {\n        println(\"${v}\")\n    }", "7"),
    ("BTreeMap", "into_values", "let m = BTreeMap.from([(\"a\", 8)])\n    for v in m.into_values() {\n        println(\"${v}\")\n    }", "8"),
];

#[test]
fn every_fix_applies_and_prints_the_same_in_both_engines() {
    let with_a_fix: BTreeSet<_> = removed()
        .all()
        .iter()
        .filter(|m| m.write.is_some())
        .map(|m| (m.on.as_str(), m.name.as_str()))
        .collect();
    assert_eq!(
        with_a_fix,
        WITH_A_FIX
            .iter()
            .map(|(on, name, ..)| (*on, *name))
            .collect(),
        "a row with `write` needs a program here"
    );
    let mut src = String::from("use std::collections::{HashMap, BTreeMap}\n\n");
    for (on, name, body, _) in WITH_A_FIX {
        src.push_str(&format!(
            "fn {}_{name}() {{\n    {body}\n}}\n\n",
            on.to_lowercase()
        ));
    }
    src.push_str("fn main() {\n");
    for (on, name, ..) in WITH_A_FIX {
        src.push_str(&format!("    {}_{name}()\n", on.to_lowercase()));
    }
    src.push_str("}\n");
    let dir = program(&src);
    let fix = wj(dir.path(), &["check", "--fix", "main.wj"]);
    assert!(fix.status.success(), "{}", text(&fix));
    let o = wj(dir.path(), &["run", "--verify", "main.wj"]);
    let fixed = std::fs::read_to_string(dir.path().join("main.wj")).expect("read main.wj");
    let want: Vec<&str> = WITH_A_FIX.iter().map(|(.., prints)| *prints).collect();
    assert_eq!(
        String::from_utf8_lossy(&o.stdout)
            .lines()
            .collect::<Vec<_>>(),
        want,
        "{}\n{fixed}",
        text(&o)
    );
    assert!(
        o.status.success() && text(&o).contains("wj verify: OK"),
        "{}\n{fixed}",
        text(&o)
    );
}

#[test]
fn wj_fix_rewrites_the_calls_it_can() {
    let dir = program("fn main() {\n    let s = \"abcdef\"\n    println(s.substring(0, 2) + s.substring(3, 5))\n}\n");
    let o = wj(dir.path(), &["fix", "main.wj"]);
    let fixed = std::fs::read_to_string(dir.path().join("main.wj")).expect("read main.wj");
    assert!(
        fixed.contains("println(s[0..2] + s[3..5])"),
        "{fixed}\n{}",
        text(&o)
    );
    assert!(
        text(&o).contains("main.wj:3: `string` has no method `substring`"),
        "{}",
        text(&o)
    );
}

/// Where a call can stand, and what a receiver's type can come from.
#[test]
fn a_removed_method_is_refused_wherever_it_is_called() {
    let src = r#"
const WORD: string = "abcdef"

struct Holder { name: string }

trait Shorten {
    fn short(self, s: string) -> string {
        s.substring(0, 6)
    }
}

impl Shorten for Holder {}

fn sorted<T>(xs: Vec<T>) -> bool { xs.is_sorted() }

fn main() {
    println("${WORD.substring(0, 16)}")
    let h = Holder { name: "q" }
    println(h.name.substring(0, 19))
    let xs = ["ab", "cd"]
    for x in xs { println(x.substring(0, 21)) }
    let ys: Vec<string> = xs.map(|x| x.substring(0, 22)).collect()
    println(xs[0].trim().substring(0, 23))
    match xs.first() {
        Some(x) if x.substring(0, 25) == "a" => println("a"),
        _ => {}
    }
    while "z".substring(0, 28) == "a" {}
    println("${ys.len()} ${sorted(xs)} ${h.short("a")}")
}

@test
fn in_a_test() {
    assert_eq("abc".substring(0, 34), "a")
}
"#;
    let dir = program(src);
    let out = text(&wj(
        dir.path(),
        &["check", "--error-format", "agent", "main.wj"],
    ));
    for (n, line) in src
        .lines()
        .enumerate()
        .filter(|(_, l)| l.contains(".substring(") || l.contains(".is_sorted("))
    {
        assert!(
            out.lines()
                .any(|l| l.starts_with(&format!("main.wj:{}:", n + 1)) && l.contains("WJ0015")),
            "line {}: `{line}` is not refused:\n{out}",
            n + 1
        );
    }
}

/// `'"'` opens no string: what follows it in the file is still code to every check that finds a name in the text.
#[test]
fn a_quote_in_a_char_literal_hides_nothing_after_it() {
    let quoted = "fn quoted(c: char) -> bool { c == '\"' }\n\n";
    let refused = |src: &str| {
        text(&wj(
            program(&format!("{quoted}{src}")).path(),
            &["check", "main.wj"],
        ))
    };
    let out = refused("fn main() {\n    println(\"abc\".substring(0, 1))\n}\n");
    assert!(
        out.contains("[WJ0015]") && out.contains("main.wj:4:19"),
        "{out}"
    );
    let out = refused("fn main() {\n    let v = [1]\n    v.push(2)\n    println(\"${v.len()} ${quoted('a')}\")\n}\n");
    assert!(out.contains("[WJ0051]"), "{out}");
}

#[test]
fn a_method_the_program_declares_is_not_the_std_one() {
    let dir = program(
        r#"
struct Line { text: string }

impl Line {
    fn substring(self, a: int, b: int) -> string { "line ${a} ${b}" }
    fn map_or(self, d: int, x: int) -> int { d + x }
    fn first(self) -> string { self.text }
}

trait Cut {
    fn char_count(self) -> int
}

impl Cut for string {
    fn char_count(self) -> int { 42 }
}

fn main() {
    let line = Line { text: "t" }
    println(line.substring(1, 2))
    println("${line.map_or(1, 2)} ${line.first()}")
    let s: string = "abc"
    println("${s.char_count()}")
}
"#,
    );
    let out = text(&wj(dir.path(), &["check", "main.wj"]));
    assert!(!out.contains("WJ0015"), "{out}");
    let o = wj(dir.path(), &["run", "--verify", "main.wj"]);
    assert_eq!(
        String::from_utf8_lossy(&o.stdout),
        "line 1 2\n3 t\n42\n",
        "{}",
        text(&o)
    );
    assert!(o.status.success(), "{}", text(&o));
}

/// A receiver without a declared type is judged only when no source the program is made of declares the name.
#[test]
fn an_untyped_receiver_is_judged_by_the_name_only_when_no_type_can_have_it() {
    let closure =
        "fn main() {\n    let short = |x| x.substring(0, 1)\n    println(short(\"ab\"))\n}\n";
    let refused = |src: &str| {
        text(&wj(program(src).path(), &["check", "main.wj"]))
            .contains("has no method `substring`: it was removed")
    };
    assert!(refused(closure));
    assert!(!refused(&format!("struct Line {{ text: string }}\n\nimpl Line {{\n    fn substring(self, a: int, b: int) -> string {{ self.text }}\n}}\n\n{closure}")), "the program has a method of that name");
    assert!(
        !refused(&format!("extern fn line() -> int\n\n{closure}")),
        "a value of a type no source declares"
    );
}

#[test]
fn a_dependencys_method_is_not_the_std_one() {
    let dir = tempfile::TempDir::new().expect("a temporary directory");
    let write = |rel: &str, text: &str| {
        let p = dir.path().join(rel);
        std::fs::create_dir_all(p.parent().expect("a parent")).expect("create the directory");
        std::fs::write(p, text).expect("write a source");
    };
    write(
        "lines/wj.toml",
        "[package]\nname = \"lines\"\nversion = \"0.1.0\"\n",
    );
    write("lines/src/lib.wj", "pub struct Line { pub text: string }\n\nimpl Line {\n    pub fn substring(self, a: int, b: int) -> string { \"line ${a} ${b}\" }\n}\n\npub fn line(text: string) -> Line { Line { text: text } }\n");
    write("app/wj.toml", "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n[dependencies]\nlines = { path = \"../lines\" }\n");
    let app = |call: &str| {
        format!("use lines::{{line, Line}}\n\nfn main() {{\n    let l = line(\"t\")\n    println({call})\n}}\n")
    };
    write("app/src/main.wj", &app("l.substring(1, 2)"));
    let o = wj(
        &dir.path().join("app"),
        &["run", "--interpret", "src/main.wj"],
    );
    assert_eq!(
        String::from_utf8_lossy(&o.stdout),
        "line 1 2\n",
        "{}",
        text(&o)
    );
    // the same call when the dependency has no such method
    write("app/src/main.wj", &app("l.text.char_count()"));
    let out = text(&wj(&dir.path().join("app"), &["check", "src/main.wj"]));
    assert!(out.contains("`string` has no method `char_count`"), "{out}");
}

/// A call the check could not judge still names its replacement when an engine refuses it.
#[test]
fn a_run_that_meets_a_removed_method_quotes_its_row() {
    let dir = program(
        "struct Line { text: string }\n\nimpl Line {\n    fn substring(self, a: int, b: int) -> string { self.text }\n}\n\nfn main() {\n    let short = |x| x.substring(0, 1)\n    println(short(\"ab\"))\n    println(Line { text: \"a\" }.substring(0, 1))\n}\n",
    );
    let o = wj(dir.path(), &["run", "--interpret", "main.wj"]);
    let out = text(&o);
    assert!(
        !o.status.success()
            && out.contains("`string` has no method `substring`")
            && out.contains("write `s[a..b]`"),
        "{out}"
    );
}
