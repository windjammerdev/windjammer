//! `use std::.. as ..` gives a standard-library name another spelling and changes nothing else: every function, type,
//! trait and constant std declares can be renamed, in a file, an inline module, a function or a block, and a module or a
//! dependency can pass the renamed item on with `pub use`. Interpreted and compiled programs print the same bytes.
//!
//! Before, a compiled build refused most of them: `use std::math::sqrt as root` (WJ0002), `use std::math as m` (WJ0098),
//! `use std::map::Map as Dict` beside a `Map` of the program (WJ0099).

use std::collections::BTreeMap;
use std::path::Path;
use std::process::{Command, Stdio};
use windjammer::check::check_sources;
use windjammer::stdlib_surface::std_functions::{STD_FUNCTIONS, STD_ITEMS};

const WJ: &str = env!("CARGO_BIN_EXE_wj");

fn write(dir: &Path, files: &[(&str, &str)]) {
    for (name, text) in files {
        let file = dir.join(name);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }
}

/// What `entry` prints with each engine: the last line of its output is what the program printed.
fn printed(dir: &Path, entry: &str) -> [String; 2] {
    ["--interpret", "--compiled"].map(|engine| {
        let o = Command::new(WJ)
            .args(["run", engine, "--no-lint"])
            .arg(entry)
            .current_dir(dir)
            .env("NO_COLOR", "1")
            .stdin(Stdio::null())
            .output()
            .unwrap();
        let (out, err) = (
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr),
        );
        assert!(
            o.status.success(),
            "{entry} {engine}: {:?}\n{out}{err}",
            o.status.code()
        );
        out.lines().last().unwrap_or_default().to_string()
    })
}

fn both_print(program: &str, expected: &str) {
    let tmp = tempfile::tempdir().unwrap();
    write(tmp.path(), &[("main.wj", program)]);
    assert_eq!(printed(tmp.path(), "main.wj"), [expected, expected]);
}

#[test]
fn a_renamed_function_beside_an_own_one_with_its_name() {
    both_print(
        "use std::math::sqrt as root\n\nfn sqrt(x: float) -> float { x + 100.0 }\n\nfn main() {\n    println(\"${root(2.25)} ${sqrt(1.0)}\")\n}\n",
        "1.5 101",
    );
}

#[test]
fn a_renamed_module() {
    both_print("use std::math as m\n\nfn main() {\n    println(\"${m.sqrt(6.25)} ${m::floor(2.5)} ${m::PI > 3.0}\")\n}\n", "2.5 2 true");
}

#[test]
fn a_renamed_type_beside_an_own_one_with_its_name() {
    both_print(
        "use std::map::Map as Dict\n\nstruct Map { n: int }\n\nimpl Map {\n    fn new(n: int) -> Map { Map { n: n } }\n    fn get(self) -> int { self.n }\n}\n\nfn total(d: Dict<string, int>) -> int {\n    let mut t = 0\n    for (_, v) in d { t = t + v }\n    t\n}\n\nfn main() {\n    let mut d: Dict<string, int> = Dict::new()\n    d.insert(\"a\", 2)\n    d.insert(\"b\", 5)\n    let own = Map::new(9)\n    println(\"${own.get()} ${d.get(\"a\").unwrap_or(0)} ${d.contains_key(\"z\")} ${total(d)}\")\n}\n",
        "9 2 false 7",
    );
}

#[test]
fn renamed_enums_and_traits_beside_own_ones() {
    both_print(
        "use std::log::LogLevel as Level\nuse std::fmt::Display as Show\nuse std::map::OrderedSet as Bag\nuse std::map::OrderedMap\n\nenum LogLevel { Warn, Off }\n\ntrait Display { fn go(self) -> int }\n\nstruct P { x: int }\n\nimpl Display for P { fn go(self) -> int { self.x } }\n\nfn std_name(l: Level) -> string { match l { Level::Warn => \"std warn\", _ => \"std other\" } }\n\nfn own_name(l: LogLevel) -> string { match l { LogLevel::Warn => \"own warn\", LogLevel::Off => \"own off\" } }\n\nfn show<T: Show>(t: T) -> string { \"${t}\" }\n\nfn main() {\n    let mut b: Bag<int> = Bag::new()\n    b.insert(4)\n    let mut m: OrderedMap<string, int> = OrderedMap::new()\n    m.insert(\"a\", 1)\n    println(\"${std_name(Level::Warn)} ${own_name(LogLevel::Off)} ${show(3)} ${P { x: 4 }.go()} ${b.len()} ${m.len()}\")\n}\n",
        "std warn own off 3 4 1 1",
    );
}

/// `random::range` is the runtime's `int_range`, and a program names `Response` once it imports `std::http`: both hold under
/// a new name, also beside own names of the modules.
#[test]
fn a_renamed_module_brings_its_types_and_the_runtimes_names() {
    for own in [
        "",
        "mod random { pub fn own() -> int { 7 } }\n\nfn http() -> int { 2 }\n\n",
    ] {
        both_print(
            &format!("use std::random as dice\nuse std::random::range as pick\nuse std::http as web\n\n{own}fn status(r: Response) -> int {{ 0 }}\n\nfn main() {{\n    let a = dice::range(3, 4)\n    let b = pick(5, 6)\n    println(\"${{a >= 3}} ${{b >= 5}}\")\n}}\n"),
            "true true",
        );
    }
}

/// Three std items that the Rust side treats specially: `assert` is a macro there, `std::async` is a reserved word, and a
/// struct literal takes an enum field by the name of its variant.
#[test]
fn a_renamed_assert_an_async_function_and_a_struct_literal() {
    for (own, printed) in [("", "0"), ("struct ServerRequest { n: int }\n\n", "8")] {
        let more = if own.is_empty() {
            "0"
        } else {
            "ServerRequest { n: 8 }.n"
        };
        both_print(
            &format!("use std::test::assert as check\nuse std::async::sleep_ms_blocking as nap\nuse std::http::ServerRequest as Asked\nuse std::collections::HashMap\n\n{own}fn asked() -> Asked {{\n    Asked {{ method: \"GET\", path: \"/home\", query: HashMap::new(), headers: vec![], body: \"\" }}\n}}\n\nfn main() {{\n    check(1 < 2)\n    let done = nap(1)\n    println(\"${{asked().path}} ${{{more}}}\")\n}}\n"),
            &format!("/home {printed}"),
        );
    }
}

const TEXT: &str = r#"pub use std::strings::trim as tidy
pub use std::strings as words
pub use std::log::LogLevel as Level
pub use std::math::PI as HALF_TURN

pub fn clean(s: string) -> string { words.to_upper(tidy(s)) }

pub fn counted(s: string) -> int {
    use std::map::Map as Dict
    let mut seen: Dict<string, int> = Dict::new()
    seen.insert(s, 1)
    seen.len() as int
}
"#;

/// The same uses of a module that passes std items on, whether it is the program's (`crate::text`) or a dependency.
fn uses_of(text: &str) -> String {
    format!(
        r#"use {text}::{{tidy, Level}}
use {text}::words
use {text}::HALF_TURN
use {text}::tidy as neat
use {text}::{{clean, counted}}
use std::collections::HashMap as Table
use std::cmp::Ordering as Order

mod shapes {{
    use std::math::sqrt as root
    use std::collections::HashSet as Bag
    pub fn far(a: float, b: float) -> float {{ root(a * a + b * b) }}
    pub fn kinds() -> int {{
        let mut b: Bag<string> = Bag::new()
        b.insert("a".to_string())
        b.len() as int
    }}
}}

struct HashMap {{ n: int }}

struct Holder {{ table: Table<string, int>, own: HashMap }}

fn level(l: Level) -> string {{ match l {{ Level::Warn => "warn", _ => "other" }} }}

fn compare(a: int, b: int) -> Order {{ if a < b {{ Order::Less }} else {{ Order::Greater }} }}

fn local(x: float) -> float {{
    use std::math::sqrt as root
    if x > 1.0 {{
        use std::math as m
        return m.floor(root(x)) + m::sqrt(0.0)
    }}
    let root = 5.0
    root
}}

fn main() {{
    let mut t: Table<string, int> = Table::new()
    t.insert("k", 3)
    let h = Holder {{ table: t, own: HashMap {{ n: 4 }} }}
    let less = match compare(1, 2) {{ Order::Less => "less", _ => "more" }}
    println("[${{tidy(" a ")}}] [${{neat(" b ")}}] ${{words.to_upper("c")}} ${{clean(" d ")}} ${{level(Level::Warn)}} ${{HALF_TURN > 3.0}} ${{h.table.get("k").unwrap_or(0)}} ${{h.own.n}} ${{less}} ${{shapes::far(3.0, 4.0)}} ${{shapes::kinds()}} ${{local(6.25)}} ${{local(0.5)}} ${{counted("a")}}")
}}
"#
    )
}

const USES: &str = "[a] [b] C D warn true 3 4 less 5 1 2 5 1";

#[test]
fn renamed_names_in_functions_blocks_modules_and_passed_on_by_a_module() {
    let tmp = tempfile::tempdir().unwrap();
    let main = format!("mod text\n{}", uses_of("crate::text"));
    write(
        tmp.path(),
        &[
            (
                "wj.toml",
                "[package]\nname = \"app\"\nversion = \"0.1.0\"\n",
            ),
            ("src/main.wj", &main),
            ("src/text.wj", TEXT),
        ],
    );
    assert_eq!(printed(tmp.path(), "src/main.wj"), [USES, USES]);
}

#[test]
fn renamed_names_passed_on_by_a_dependency() {
    let tmp = tempfile::tempdir().unwrap();
    let app = "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n[dependencies]\ntext = { path = \"../text\" }\n";
    write(
        tmp.path(),
        &[
            ("app/wj.toml", app),
            ("app/src/main.wj", &uses_of("text")),
            (
                "text/wj.toml",
                "[package]\nname = \"text\"\nversion = \"0.1.0\"\n",
            ),
            ("text/src/lib.wj", TEXT),
        ],
    );
    assert_eq!(
        printed(&tmp.path().join("app"), "src/main.wj"),
        [USES, USES]
    );
}

/// The Rust of `program`, function by function (`t_..`), with every std path cut to the item (`math::sqrt`, `HashMap`).
fn probes(program: &str) -> BTreeMap<String, String> {
    let tmp = tempfile::tempdir().unwrap();
    write(tmp.path(), &[("probe.wj", program)]);
    let o = Command::new(WJ)
        .args(["build", "probe.wj", "--no-cargo", "--no-lint", "-o", "out"])
        .current_dir(tmp.path())
        .env("NO_COLOR", "1")
        .output()
        .unwrap();
    assert!(
        o.status.success(),
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    );
    let rust = std::fs::read_to_string(tmp.path().join("out/probe.rs")).unwrap();
    let paths =
        regex::Regex::new(r"\b(?:windjammer_runtime|std)::(?:platform::native::)?").unwrap();
    let stems = regex::Regex::new(r"\b(\w+?)(?:_mod|_runtime)::").unwrap();
    let mut found = BTreeMap::new();
    let mut lines = rust.lines().peekable();
    while let Some(line) = lines.next() {
        let Some(name) = line
            .trim_start()
            .strip_prefix("pub fn t_")
            .or_else(|| line.trim_start().strip_prefix("fn t_"))
        else {
            continue;
        };
        let mut text = vec![line.trim()];
        while let Some(body) = lines.next_if(|l| !l.trim().starts_with('}')) {
            text.push(body.trim());
        }
        let name = name.split(['(', '<']).next().unwrap().to_string();
        found.insert(
            name,
            stems
                .replace_all(&paths.replace_all(&text.join("\n"), ""), "$1::")
                .to_string(),
        );
    }
    found
}

fn assert_same(
    plain: &BTreeMap<String, String>,
    renamed: &BTreeMap<String, String>,
    expected: usize,
    form: &str,
) {
    assert_eq!(
        (plain.len(), renamed.len()),
        (expected, expected),
        "{form}: a probe is missing from the generated Rust"
    );
    let differ: Vec<String> = plain
        .iter()
        .filter(|(k, v)| renamed[*k] != **v)
        .map(|(k, v)| format!("{k}\n  plain:   {v}\n  renamed: {}", renamed[k]))
        .collect();
    assert!(
        differ.is_empty(),
        "{form}: {} of {expected} names generate other Rust once renamed:\n{}",
        differ.len(),
        differ.join("\n")
    );
}

/// The arguments of a probe's call: one text, except where that text would not even be a call of the function.
fn arguments(module: &str, name: &str) -> &'static str {
    match (module, name) {
        ("cap", "process") => "",
        ("collections", "range" | "range_inclusive") => "1, 2",
        ("process", "exit") => "1",
        ("json", "set") => "v, a, b",
        _ => "a",
    }
}

/// Every function of every std module, called by a renamed import, generates the Rust of the plain `module::name(..)`;
/// also when the program has a function of that name and a module of the module's name.
#[test]
fn every_std_function_can_be_renamed() {
    // `std::mcp` runs only in the interpreter: a compiled build refuses it by any name
    let all: Vec<(&str, &str)> = STD_FUNCTIONS
        .iter()
        .filter(|(m, _)| *m != "mcp")
        .flat_map(|(m, fs)| fs.iter().map(move |f| (*m, *f)))
        .collect();
    let program = |head: String, call: &dyn Fn(&str, &str) -> String| {
        let probes: String = all.iter().map(|(m, f)| format!("fn t_{m}_{f}(a: string, b: string, v: std::json::Value) {{ let x = {}({}) }}\n", call(m, f), arguments(m, f))).collect();
        format!("{head}{probes}mod inner {{ pub fn one() -> int {{ 1 }} }}\nfn main() {{}}\n")
    };
    let plain = probes(&program(
        STD_FUNCTIONS
            .iter()
            .map(|(m, _)| format!("use std::{m}\n"))
            .collect(),
        &|m, f| format!("{m}::{f}"),
    ));
    let imports: String = all
        .iter()
        .map(|(m, f)| format!("use std::{m}::{f} as re_{m}_{f}\n"))
        .collect();
    let named = |rust: BTreeMap<String, String>| -> BTreeMap<String, String> {
        rust.into_iter()
            .map(|(k, v)| {
                let (m, f) = all.iter().find(|(m, f)| k == format!("{m}_{f}")).unwrap();
                (k, v.replace(&format!("re_{m}_{f}("), &format!("{m}::{f}(")))
            })
            .collect()
    };
    let renamed = |head: String| named(probes(&program(head, &|m, f| format!("re_{m}_{f}"))));
    assert_same(&plain, &renamed(imports.clone()), all.len(), "renamed");

    // `float`, `bool`, `string` and `async` cannot name an item of a program
    let declarable = |n: &&str| !["float", "bool", "string", "async"].contains(n);
    let own: std::collections::BTreeSet<&str> =
        all.iter().map(|(_, f)| *f).filter(declarable).collect();
    let own_functions: String = own
        .iter()
        .map(|f| format!("fn {f}(a: string) -> string {{ a }}\n"))
        .collect();
    let own_modules: String = STD_FUNCTIONS
        .iter()
        .map(|(m, _)| *m)
        .filter(declarable)
        .map(|m| format!("mod {m} {{ pub fn one() -> int {{ 1 }} }}\n"))
        .collect();
    assert_same(
        &plain,
        &renamed(format!("{imports}{own_functions}{own_modules}")),
        all.len(),
        "renamed beside own names",
    );
}

/// Every type, trait and constant of every std module, renamed, generates the Rust of its own name; also when the module
/// declares a type of that name.
#[test]
fn every_std_item_can_be_renamed() {
    let all: Vec<(&str, &str)> = STD_ITEMS
        .iter()
        .filter(|(m, _)| *m != "mcp")
        .flat_map(|(m, items)| items.iter().map(move |i| (*m, *i)))
        .collect();
    // `own` is what the program's own type is called, given the std item's name
    let program = |renamed: bool, own: &dyn Fn(&str) -> String| {
        let probe = |(m, i): &(&str, &str)| {
            let (import, name) = if renamed {
                (format!("use std::{m}::{i} as Re{i}"), format!("Re{i}"))
            } else {
                (format!("use std::{m}::{i}"), i.to_string())
            };
            let constant = i.chars().all(|c| !c.is_lowercase());
            let (param, body) = if constant {
                (
                    "bool".to_string(),
                    format!("let b = {name}\n        println(b)"),
                )
            } else {
                (
                    name.clone(),
                    format!("let b: {name} = {name}::new()\n        b.set(a)"),
                )
            };
            format!("mod in_{m}_{i} {{\n    {import}\n    pub struct {} {{ n: int }}\n    pub fn t_{m}_{i}(a: {param}) {{\n        {body}\n    }}\n}}\n", own(i))
        };
        let rust = probes(&(all.iter().map(probe).collect::<String>() + "fn main() {}\n"));
        // `cap::Clock`, through its module, and `Clock`, as imported, are one path
        rust.into_iter()
            .map(|(k, v)| {
                let (m, i) = all.iter().find(|(m, i)| k == format!("{m}_{i}")).unwrap();
                let mut v = v
                    .replace(&format!("Re{i}"), i)
                    .replace(&format!("{m}::{i}"), i);
                // `cap` and `random` both have an `Rng`: this one file, which imports each in a module of its own, writes the
                // plain one of `random` through `cap`
                v = v.replace("cap::Rng", "Rng");
                // a `Copy` type of std beside an own type of its name is cloned where it could be copied
                if matches!(*i, "HttpMethod" | "LogLevel" | "SubprocessHandle") {
                    v = v.replace("(a.clone())", "(a)");
                }
                (k, v)
            })
            .collect()
    };
    let other = |i: &str| format!("Other{i}");
    let plain = program(false, &other);
    assert_same(&plain, &program(true, &other), all.len(), "renamed");
    assert_same(
        &plain,
        &program(true, &str::to_string),
        all.len(),
        "renamed beside own names",
    );
}

/// The JavaScript and Go backends read the same resolved program: renamed functions, modules and collections, beside own
/// types and modules of the same names.
#[test]
fn renamed_names_build_for_javascript_and_go() {
    let program = "use std::math::sqrt as root\nuse std::strings as words\nuse std::collections::HashMap as Table\n\nmod math { pub fn own() -> int { 7 } }\n\nstruct HashMap { n: int }\n\nimpl HashMap { fn new() -> HashMap { HashMap { n: 9 } } }\n\nfn main() {\n    let mut t: Table<string, int> = Table::new()\n    t.insert(\"a\", 1)\n    println(\"${root(2.25)} ${math::own()} ${words::to_upper(\"ab\")} ${t.len()} ${HashMap::new().n}\")\n}\n";
    let expected = "1.5 7 AB 1 9";
    both_print(program, expected);
    for (target, run) in [
        ("javascript", ["node", "main.mjs", ""]),
        ("go", ["go", "run", "."]),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        write(tmp.path(), &[("main.wj", program)]);
        let o = Command::new(WJ)
            .args([
                "build",
                "main.wj",
                "--target",
                target,
                "--no-lint",
                "-o",
                "out",
            ])
            .current_dir(tmp.path())
            .env("NO_COLOR", "1")
            .output()
            .unwrap();
        assert!(
            o.status.success(),
            "{target}: {}{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        );
        // running it needs the target's own tools; the build is checked without them
        if let Ok(o) = Command::new(run[0])
            .args(run[1..].iter().filter(|a| !a.is_empty()))
            .current_dir(tmp.path().join("out"))
            .output()
        {
            assert_eq!(
                String::from_utf8_lossy(&o.stdout).trim_end(),
                expected,
                "{target}: {}",
                String::from_utf8_lossy(&o.stderr)
            );
        }
    }
}

/// What a check decides about a std call it decides about the renamed one.
#[test]
fn a_check_sees_through_the_new_name() {
    let codes = |main: &str| -> Vec<String> {
        let files = [("main.wj".to_string(), main.to_string())];
        check_sources(Path::new("."), &files)
            .into_iter()
            .filter(|d| d.is_error())
            .map(|d| d.code.to_string())
            .collect()
    };
    let call = |import: &str, call: &str| {
        codes(&format!(
            "use {import}\n\nfn main() {{\n    println(\"${{{call}}}\")\n}}\n"
        ))
    };
    for (plain, renamed) in [
        (
            call("std::math::sqrt", "sqrt(4.0)"),
            call("std::math::sqrt as root", "root(4.0)"),
        ),
        (
            call("std::math", "math::sqrt(\"a\")"),
            call("std::math as m", "m::sqrt(\"a\")"),
        ),
        (
            call("std::math::sqrt", "sqrt()"),
            call("std::math::sqrt as root", "root()"),
        ),
    ] {
        assert_eq!(plain, renamed);
    }
}

/// A package whose grant reads `data/` and writes nothing.
const NO_WRITE: &str =
    "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n[capabilities]\nfs.read = [\"data/**\"]\n";

/// The text of `wj` run with `args` in `dir`: exit code and both streams.
fn wj_in(dir: &Path, args: &[&str]) -> (Option<i32>, String) {
    let o = Command::new(WJ)
        .args(args)
        .current_dir(dir)
        .env("NO_COLOR", "1")
        .env_remove("WJ_AGENT")
        .env_remove("WJ_ERROR_FORMAT")
        .env_remove("WJ_PROGRESS")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    (
        o.status.code(),
        format!(
            "{}{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        ),
    )
}

/// The error codes in `out`, each once, in order.
fn codes_in(out: &str) -> Vec<String> {
    let mut codes: Vec<String> = out
        .match_indices("WJ")
        .filter_map(|(i, _)| {
            let digits = out.get(i + 2..i + 6)?;
            digits
                .bytes()
                .all(|b| b.is_ascii_digit())
                .then(|| format!("WJ{digits}"))
        })
        .collect();
    codes.sort();
    codes.dedup();
    codes
}

/// What `wj check`, the build gate and `wj run` with each engine say about the package `files`, and whether `out.txt`
/// was made.
fn verdicts(files: &[(&str, &str)]) -> (Vec<Vec<String>>, Vec<Option<i32>>, bool, String) {
    let tmp = tempfile::tempdir().unwrap();
    write(tmp.path(), files);
    let dir = tmp.path();
    let mut codes = Vec::new();
    let mut exits = Vec::new();
    let mut said = String::new();
    for args in [
        &["check", "src/main.wj"][..],
        &["build", "src/main.wj", "-o", "out", "--no-cargo"],
        &["run", "--interpret", "--no-lint", "src/main.wj"],
        &["run", "--compiled", "--no-lint", "src/main.wj"],
    ] {
        let (exit, out) = wj_in(dir, args);
        codes.push(codes_in(&out));
        exits.push(exit);
        said.push_str(&format!("{}: {exit:?}\n{out}\n", args.join(" ")));
    }
    (codes, exits, dir.join("out.txt").exists(), said)
}

/// The write the grant refuses, called as std spells it: what a renamed spelling must match.
const PLAIN_WRITE: &str = "use std::fs\n\nfn main() {\n    let r = fs::write(\"out.txt\", \"x\")\n    println(\"ran\")\n}\n";

/// `files` call `std::fs::write` by another spelling in a package that grants no write: `wj check`, the build gate and
/// both engines refuse it with the codes and exit status they give the plain call, and no file is written.
fn refused_like_a_plain_write(name: &str, files: &[(&str, &str)]) {
    let (plain_codes, plain_exits, plain_made, plain) =
        verdicts(&[("wj.toml", NO_WRITE), ("src/main.wj", PLAIN_WRITE)]);
    assert!(
        plain_codes
            .iter()
            .all(|c| c.contains(&"WJ0040".to_string()))
            && plain_exits.iter().all(|e| e.is_some_and(|e| e != 0))
            && !plain_made,
        "{plain}"
    );
    let (codes, exits, made, said) = verdicts(files);
    assert_eq!(codes, plain_codes, "{name}:\n{said}\nplain:\n{plain}");
    assert_eq!(exits, plain_exits, "{name}:\n{said}\nplain:\n{plain}");
    assert!(!made, "{name}: the write reached the file system\n{said}");
}
#[test]
fn a_renamed_write_is_refused_like_the_write() {
    refused_like_a_plain_write(
        "renamed function",
        &[
            ("wj.toml", NO_WRITE),
            (
                "src/main.wj",
                "use std::fs::write as save\n\nfn main() {\n    let r = save(\"out.txt\", \"x\")\n    println(\"ran\")\n}\n",
            ),
        ],
    );
}

#[test]
fn a_write_passed_on_by_a_module_is_refused_like_the_write() {
    refused_like_a_plain_write(
        "re-exported function",
        &[
            ("wj.toml", NO_WRITE),
            ("src/store.wj", "pub use std::fs::write as save\n"),
            (
                "src/main.wj",
                "mod store\n\nuse crate::store::save\n\nfn main() {\n    let r = save(\"out.txt\", \"x\")\n    println(\"ran\")\n}\n",
            ),
        ],
    );
}

#[test]
fn a_write_through_a_renamed_module_is_refused_like_the_write() {
    refused_like_a_plain_write(
        "renamed module",
        &[
            ("wj.toml", NO_WRITE),
            (
                "src/main.wj",
                "use std::fs as disk\n\nfn main() {\n    let r = disk::write(\"out.txt\", \"x\")\n    println(\"ran\")\n}\n",
            ),
        ],
    );
}

/// Two globs that bring in `root` as two different items: `root` stands for neither, so it is not renamed to either
/// std function. Two std functions: both engines refuse the call. A std function and one of the program's: the build
/// refuses it, and no engine calls the std one; the interpreter's own choice between two globbed items of the program is
/// WJ0215's to refuse. A clash on a name the program does not use is no error.
#[test]
fn a_name_two_globs_bring_in_as_different_items_is_not_renamed() {
    let main = "mod a\nmod b\n\nuse crate::a::*\nuse crate::b::*\n\nfn main() {\n    println(\"${root(6.25)}\")\n}\n";
    let unused =
        "mod a\nmod b\n\nuse crate::a::*\nuse crate::b::*\n\nfn main() {\n    println(\"ok\")\n}\n";
    for (b, refused) in [
        (
            "pub use std::math::floor as root\n",
            &["--interpret", "--compiled"][..],
        ),
        (
            "pub fn root(x: float) -> float { x + 100.0 }\n",
            &["--compiled"],
        ),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        write(
            tmp.path(),
            &[
                (
                    "wj.toml",
                    "[package]\nname = \"app\"\nversion = \"0.1.0\"\n",
                ),
                ("src/a.wj", "pub use std::math::sqrt as root\n"),
                ("src/b.wj", b),
                ("src/main.wj", main),
                ("src/unused.wj", unused),
            ],
        );
        for engine in ["--interpret", "--compiled"] {
            let (code, out) = wj_in(tmp.path(), &["run", engine, "--no-lint", "src/main.wj"]);
            let lines: Vec<&str> = out.lines().map(str::trim).collect();
            for std_result in ["2.5", "6"] {
                assert!(
                    !lines.contains(&std_result),
                    "{b} {engine}: called a std function:\n{out}"
                );
            }
            if refused.contains(&engine) {
                assert_ne!(code, Some(0), "{b} {engine}: ran:\n{out}");
                assert!(
                    !lines.contains(&"106.25"),
                    "{b} {engine}: printed a result:\n{out}"
                );
            }
            let (code, out) = wj_in(tmp.path(), &["run", engine, "--no-lint", "src/unused.wj"]);
            assert_eq!(
                code,
                Some(0),
                "{b} {engine}: an unused clash was refused:\n{out}"
            );
        }
    }
}
