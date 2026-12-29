#![cfg(any(
    not(any(
        feature = "parser_tests",
        feature = "analyzer_tests",
        feature = "codegen_tests",
        feature = "interpreter_tests",
        feature = "conformance_tests",
        feature = "integration_tests",
    )),
    feature = "integration_tests",
))]

//! WJ0216: a name of the program and a std name imported by name are in scope together (`use std::math::sqrt` beside
//! `fn sqrt`). `wj check` said nothing before: the interpreter ran the program's own, and the compiled build was refused by
//! rustc (E0255), or, with the import in a function body, ran std's and printed another number.
//!
//! The names come from std's own tables, so a new std name is covered without a change here.

use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};
use windjammer::check::check_sources;
use windjammer::stdlib_surface::std_functions::{STD_FUNCTIONS, STD_ITEMS};
use windjammer::stdlib_surface::std_modules;

const WJ: &str = env!("CARGO_BIN_EXE_wj");
const MAIN: &str = "fn main() {\n    println(\"ran\")\n}\n";

fn wj(dir: &Path, args: &[&str]) -> (bool, String) {
    let o = Command::new(WJ)
        .args(args)
        .current_dir(dir)
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let text = [o.stdout, o.stderr].map(|b| String::from_utf8_lossy(&b).into_owned());
    (o.status.success(), text.concat())
}

fn write(dir: &Path, files: &[(&str, &str)]) {
    for (name, text) in files {
        let file = dir.join(name);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    }
}

/// The errors `wj check` reports for one file, as `(line, message, help)`, and nothing but this rule's.
fn clashes(source: &str) -> Vec<(usize, String, String)> {
    let found = check_sources(
        Path::new("."),
        &[("main.wj".to_string(), source.to_string())],
    );
    let errors = found.iter().filter(|d| d.is_error());
    errors
        .map(|d| {
            assert_eq!(d.code, "WJ0216", "{}\n{source}", d.message);
            let line = d.primary_span.as_ref().map_or(0, |s| s.line_start);
            (line, d.message.clone(), d.help.join(" "))
        })
        .collect()
}

fn accepted(source: &str) {
    assert_eq!(clashes(source), Vec::new(), "{source}");
}

/// `source` has one clash, reported on the line that holds `// here`.
fn clash(source: &str) -> (String, String) {
    let found = clashes(source);
    let here = source.lines().position(|l| l.contains("// here")).unwrap() + 1;
    let [(line, message, help)] = &found[..] else {
        panic!("{found:?}\n{source}")
    };
    assert_eq!(*line, here, "{message}\n{source}");
    (message.clone(), help.clone())
}

/// Every function and every other item std declares, as `(module, name, is_function)`: the function and item tables, and
/// the names of the modules those leave out (`io::println`, `time::Duration`).
fn std_names() -> Vec<(&'static str, &'static str, bool)> {
    let functions = STD_FUNCTIONS
        .iter()
        .flat_map(|(m, fs)| fs.iter().map(move |f| (*m, *f, true)));
    let items = STD_ITEMS
        .iter()
        .flat_map(|(m, is)| is.iter().map(move |i| (*m, *i, false)));
    let others = std_modules::windjammer().flat_map(|m| {
        let names = std_modules::types(m).unwrap_or_default().iter();
        names.map(move |n| (m, *n, false))
    });
    let mut names: Vec<_> = functions.chain(items).chain(others).collect();
    names.sort_by_key(|(m, n, is_function)| (*m, *n, !is_function));
    names.dedup_by_key(|(m, n, _)| (*m, *n));
    names
}

/// The declaration a program makes of a std name.
fn own(name: &str, is_function: bool) -> String {
    if is_function {
        format!("pub fn {name}() -> int {{ 1 }}")
    } else {
        format!("pub struct {name} {{ pub n: int }}")
    }
}

/// A program can call `random::bool`, but it cannot declare a function of that name: `bool` is a word of the language.
fn can_be_declared(name: &str, is_function: bool) -> bool {
    let source = format!("{}\n\n{MAIN}", own(name, is_function));
    let found = check_sources(Path::new("."), &[("main.wj".to_string(), source)]);
    !found.iter().any(|d| d.code == "WJ0011")
}

/// A program with one module per std name: `import` writes the module's `use`, and the module declares the name itself.
fn program_of(names: &[(&str, &str, bool)], import: impl Fn(&str, &str) -> String) -> String {
    let mut text = String::new();
    for (i, (module, name, is_function)) in names.iter().enumerate() {
        let (import, own) = (import(module, name), own(name, *is_function));
        text += &format!("mod m{i} {{\n    {import}\n    {own}\n}}\n\n");
    }
    text + MAIN
}

#[test]
fn every_std_name_clashes_only_when_it_is_imported_under_the_programs_name() {
    let (names, words): (Vec<_>, Vec<_>) = std_names()
        .into_iter()
        .partition(|(_, n, is_function)| can_be_declared(n, *is_function));
    assert!(
        names.len() > 500 && words.len() < 10,
        "{} {words:?}",
        names.len()
    );

    let plain = clashes(&program_of(&names, |m, n| format!("use std::{m}::{n}")));
    let missed: Vec<_> = names
        .iter()
        .filter(|(m, n, _)| {
            !plain.iter().any(|(_, text, _)| {
                text.starts_with(&format!("`{n}` clashes with `std::{m}::{n}`, "))
            })
        })
        .collect();
    assert!(missed.is_empty(), "not refused: {missed:?}");
    assert_eq!(plain.len(), names.len(), "one report each");

    accepted(&program_of(&names, |_, _| String::new()));
    accepted(&program_of(&names, |m, n| {
        format!("use std::{m}::{n} as other_{n}")
    }));
}

#[test]
fn the_message_names_both_and_offers_a_fix() {
    let (message, help) = clash("use std::math::sqrt\n\nfn sqrt(x: float) -> float { // here\n    x\n}\n\nfn main() {\n    println(\"${sqrt(4.0)}\")\n}\n");
    assert_eq!(message, "`sqrt` clashes with `std::math::sqrt`, which `use std::math::sqrt` brings into the same module");
    assert_eq!(help, "rename your own `sqrt`, or import the std one under another name: `use std::math::sqrt as std_sqrt`");

    // the name offered is not one the module has
    let (_, help) = clash("use std::math::sqrt\n\nfn std_sqrt() -> int { 1 }\n\nfn sqrt() -> int { 2 } // here\n\nfn main() {\n    println(\"${sqrt()} ${std_sqrt()}\")\n}\n");
    assert!(help.ends_with("`use std::math::sqrt as ..`"), "{help}");
}

/// A name that is also in scope without an import clashes like any other once it is imported. Without the import, nothing
/// changes here.
#[test]
fn an_imported_println_or_assert_clashes_too() {
    for (path, own) in [
        ("std::io::println", "fn println(s: string) { print(s) }"),
        ("std::io::eprintln", "fn eprintln(s: string) { print(s) }"),
        (
            "std::test::assert_eq",
            "fn assert_eq(a: int, b: int) { print(\"${a} ${b}\") }",
        ),
        (
            "std::test::assert",
            "fn assert(ok: bool) { print(\"${ok}\") }",
        ),
        ("std::collections::HashSet", "struct HashSet { n: int }"),
        ("std::time::Duration", "struct Duration { n: int }"),
    ] {
        let name = path.rsplit("::").next().unwrap();
        let main = "fn main() {\n    print(\"ran\")\n}\n";
        let (message, help) = clash(&format!("use {path}\n\n{own} // here\n\n{main}"));
        assert!(
            message.starts_with(&format!("`{name}` clashes with `{path}`")),
            "{message}"
        );
        assert!(
            help.contains(&format!("rename your own `{name}`"))
                && help.contains(&format!("`use {path} as ")),
            "{help}"
        );
        accepted(&format!("{own}\n\n{main}"));
        accepted(&format!("use {path} as other\n\n{own}\n\n{main}"));
    }
}

/// Both places are shown, the program's name first.
#[test]
fn both_places_are_shown() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), &[("main.wj", "use std::math::sqrt\n\n/// Not the root: sqrt\n@inline\npub fn sqrt(x: float) -> float {\n    if x > 1.0 {\n        return sqrt(x / 2.0)\n    }\n    x\n}\n\nfn main() {\n    println(\"${sqrt(4.0)}\")\n}\n")]);
    let (ok, out) = wj(dir.path(), &["check", "main.wj"]);
    assert!(!ok && out.contains("main.wj:5:8"), "{out}");
    assert!(
        out.contains("1 | use std::math::sqrt")
            && out.contains("`std::math::sqrt` is imported here"),
        "{out}"
    );
}

/// Every kind of item, and every way to write the import.
#[test]
fn every_kind_of_item_and_every_way_to_import() {
    for source in [
        "use std::collections::HashMap\n\nstruct HashMap { n: int } // here\n\n",
        "use std::cmp::Ordering\n\nenum Ordering { Up, Down } // here\n\n",
        "use std::collections::HashSet\n\ntrait HashSet { fn id(self) -> int } // here\n\n",
        "use std::collections::HashMap\n\ntype HashMap = int // here\n\n",
        "use std::math::PI\n\nconst PI: float = 3.0 // here\n\n",
        "use std::math::PI\n\npub static PI: float = 3.0 // here\n\n",
        // a function beside a type: the interpreter took the function for both
        "use std::map::Map\n\nfn Map(n: int) -> int { n } // here\n\n",
        // in a group, under another name, through the program's own `pub use`, and passed on with `pub use`
        "use std::cmp::{max, min}\n\nfn min(a: int) -> int { a } // here\n\n",
        "use std::cmp::max as biggest\n\nfn biggest(a: int) -> int { a } // here\n\n",
        "mod prelude {\n    pub use std::cmp::min\n}\n\nuse prelude::min\n\nfn min(a: int) -> int { a } // here\n\n",
        "pub use std::cmp::min\n\nfn min(a: int) -> int { a } // here\n\n",
        // in an inline module, before the import
        "mod shapes {\n    pub fn min(a: int) -> int { a } // here\n    use std::cmp::min\n}\n\n",
        // a std module and a type: both can start a path
        "use std::json\n\nstruct json { n: int } // here\n\n",
    ] {
        clash(&format!("{source}{MAIN}"));
    }
}

/// An item of another module of the program, imported by name, is the program's name too.
#[test]
fn an_own_item_imported_from_another_module_clashes() {
    let shapes = "mod shapes {\n    pub fn sqrt(x: float) -> float { x }\n}\n\n";
    let (message, _) = clash(&format!(
        "{shapes}use shapes::sqrt // here\nuse std::math::sqrt\n\n{MAIN}"
    ));
    assert!(
        message.starts_with("`sqrt` (`shapes::sqrt`) clashes with `std::math::sqrt`"),
        "{message}"
    );
    accepted(&format!(
        "{shapes}use shapes::sqrt as same\nuse std::math::sqrt\n\n{MAIN}"
    ));
    accepted(&format!("{shapes}use std::math::sqrt\n\n{MAIN}"));
}

/// An import in a body is in scope beside the module's names. The compiled build ran std's function here and the
/// interpreter the program's.
#[test]
fn an_import_in_a_body_clashes_with_the_names_around_it() {
    let own = "fn sqrt(x: float) -> float { x } // here\n\n";
    let (message, _) = clash(&format!(
        "{own}fn main() {{\n    use std::math::sqrt\n    println(\"${{sqrt(4.0)}}\")\n}}\n"
    ));
    assert!(
        message.ends_with("which `use std::math::sqrt` brings into the same scope"),
        "{message}"
    );
    clash(&format!("{own}fn main() {{\n    if true {{\n        use std::math::sqrt\n        println(\"${{sqrt(4.0)}}\")\n    }}\n}}\n"));

    let shapes = "mod shapes {\n    pub fn sqrt(x: float) -> float { x }\n}\n\n";
    for body in [
        "use std::math::sqrt\n\nfn main() {\n    use shapes::sqrt // here\n    println(\"${sqrt(4.0)}\")\n}\n",
        "use shapes::sqrt // here\n\nfn main() {\n    use std::math::sqrt\n    println(\"${sqrt(4.0)}\")\n}\n",
        "fn main() {\n    use shapes::sqrt // here\n    use std::math::sqrt\n    println(\"${sqrt(4.0)}\")\n}\n",
        "fn main() {\n    use std::math::sqrt\n    if true {\n        use shapes::sqrt // here\n        println(\"${sqrt(4.0)}\")\n    }\n}\n",
    ] {
        clash(&format!("{shapes}{body}"));
    }
    // two bodies are two scopes, and a module's own name is not in scope outside of it
    accepted(&format!("{shapes}fn a() -> float {{\n    use shapes::sqrt\n    sqrt(4.0)\n}}\n\nfn b() -> float {{\n    use std::math::sqrt\n    sqrt(4.0)\n}}\n\n{MAIN}"));
}

/// Shadowing, methods, fields, names of other modules and a std module beside a function stay as they were.
#[test]
fn what_is_not_a_clash() {
    for source in [
        "use std::math::sqrt\n\nfn f(sqrt: float) -> float { sqrt }\n\nfn main() {\n    let a = sqrt(4.0)\n    let sqrt = f(a)\n    let g = |sqrt| sqrt + 1.0\n    println(\"${sqrt} ${g(1.0)}\")\n}\n",
        "use std::math::sqrt\n\nstruct D { sqrt: float }\n\nimpl D {\n    fn sqrt(self) -> float { sqrt(self.sqrt) }\n}\n\nfn main() {\n    println(\"${D { sqrt: 4.0 }.sqrt()}\")\n}\n",
        "use std::math::sqrt\n\nmod shapes {\n    pub fn sqrt(x: float) -> float { x }\n}\n\nfn main() {\n    println(\"${sqrt(4.0)} ${shapes::sqrt(4.0)}\")\n}\n",
        "use std::log\n\nfn log(m: string) -> string { m }\n\nfn main() {\n    println(log(\"x\"))\n}\n",
        "use std::math as m\n\nfn m(x: float) -> float { x }\n\nfn main() {\n    println(\"${m(4.0)}\")\n}\n",
        "use std::math::sqrt\nuse std::math::sqrt as root\n\nmod sqrt {\n    pub fn go() -> int { 7 }\n}\n\nfn main() {\n    println(\"${sqrt(4.0)} ${sqrt::go()} ${root(4.0)}\")\n}\n",
        "use std::math\n\nfn sqrt(x: float) -> float { x }\n\nfn main() {\n    println(\"${sqrt(4.0)} ${math::sqrt(4.0)} ${math.sqrt(4.0)}\")\n}\n",
    ] {
        accepted(source);
    }
}

/// `main.wj` and `lib.wj` of one package are two roots: what one imports is not in scope in the other.
#[test]
fn a_name_is_in_scope_in_its_own_file() {
    let dir = tempfile::tempdir().unwrap();
    let toml = "[package]\nname = \"pkg\"\nversion = \"0.1.0\"\n";
    let own = "pub fn sqrt(x: float) -> float {\n    x\n}\n";
    write(
        dir.path(),
        &[
            ("wj.toml", toml),
            ("src/lib.wj", own),
            (
                "src/main.wj",
                "use std::math::sqrt\n\nfn main() {\n    println(\"${sqrt(4.0)}\")\n}\n",
            ),
        ],
    );
    let (ok, out) = wj(dir.path(), &["check"]);
    assert!(ok && !out.contains("WJ0216"), "{out}");
    // a file of the package is a module of it: the interpreter ran the package's `strings`, the compiled build std's
    let main = "use std::strings\n\nfn main() {\n    println(strings::trim(\" a \"))\n}\n";
    write(
        dir.path(),
        &[
            (
                "src/strings.wj",
                "pub fn trim(s: string) -> string { \"own\" }\n",
            ),
            ("src/main.wj", main),
        ],
    );
    let (ok, out) = wj(dir.path(), &["check"]);
    assert!(
        !ok && out.contains("`strings` clashes with `std::strings`")
            && out.contains("main.wj:1:10"),
        "{out}"
    );
    write(
        dir.path(),
        &[("src/main.wj", &format!("mod strings\n{main}"))],
    );
    let (ok, out) = wj(dir.path(), &["check"]);
    assert!(
        !ok && out.contains("`strings` clashes with `std::strings`") && out.contains("main.wj:1:5"),
        "{out}"
    );
    let renamed = main
        .replace("use std::strings", "use std::strings as text")
        .replace("strings::trim", "text::trim");
    write(dir.path(), &[("src/main.wj", &renamed)]);
    let (ok, out) = wj(dir.path(), &["check"]);
    assert!(ok && !out.contains("WJ0216"), "{out}");
    // and a clash in a file that is not the root is found in that file
    write(
        dir.path(),
        &[
            ("src/lib.wj", "pub mod area\n"),
            ("src/area.wj", &format!("use std::math::sqrt\n\n{own}")),
        ],
    );
    let (ok, out) = wj(dir.path(), &["check"]);
    assert!(
        !ok && out.contains("error[WJ0216]") && out.contains("area.wj:3:8"),
        "{out}"
    );
}

/// A dependency runs in the program, so its clash stops the program too.
#[test]
fn a_clash_in_a_dependency_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), &[
        ("shapes/wj.toml", "[package]\nname = \"shapes\"\nversion = \"0.1.0\"\n\n[lib]\n"),
        ("shapes/src/lib.wj", "fn sqrt(x: float) -> float {\n    x\n}\n\npub fn root(x: float) -> float {\n    use std::math::sqrt\n    sqrt(x)\n}\n"),
        ("app/wj.toml", "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n[dependencies]\nshapes = { path = \"../shapes\" }\n"),
        ("app/src/main.wj", "use shapes::root\n\nfn main() {\n    println(\"ran ${root(4.0)}\")\n}\n"),
    ]);
    for args in [
        ["check", "."].as_slice(),
        &["run", "--interpret", "src/main.wj"],
    ] {
        let (ok, out) = wj(&dir.path().join("app"), args);
        assert!(
            !ok && !out.lines().any(|l| l.starts_with("ran")),
            "{args:?}: {out}"
        );
        assert!(
            out.contains("error[WJ0216]") && out.contains("lib.wj:1:4"),
            "{args:?}: {out}"
        );
    }
}

/// The program that printed 4 interpreted and 2 compiled: every command stops on it with the same error, before anything
/// runs or is generated.
#[test]
fn every_engine_refuses_the_same_program() {
    let dir = tempfile::tempdir().unwrap();
    let body = "fn sqrt(x: float) -> float {\n    x\n}\n\nfn root() -> float {\n    use std::math::sqrt\n    sqrt(4.0)\n}\n\n";
    write(
        dir.path(),
        &[
            ("main.wj", &format!("{body}fn main() {{\n    println(\"ran ${{root()}}\")\n}}\n")),
            ("root_test.wj", &format!("{body}@test\nfn the_root() {{\n    println(\"ran\")\n    assert_eq(root(), 2.0)\n}}\n")),
        ],
    );
    let commands: [&[&str]; 8] = [
        &["check", "main.wj"],
        &["run", "--interpret", "main.wj"],
        &["run", "--compiled", "main.wj"],
        &["build", "main.wj", "--output", "out", "--no-cargo"],
        &[
            "build",
            "main.wj",
            "--output",
            "out-js",
            "--target",
            "javascript",
        ],
        &["build", "main.wj", "--output", "out-go", "--target", "go"],
        &["test", "--interpret", "root_test.wj"],
        &["test", "--compiled", "root_test.wj"],
    ];
    for args in commands {
        let (ok, out) = wj(dir.path(), args);
        assert!(
            !ok && !out.lines().any(|l| l.starts_with("ran")),
            "{args:?} must refuse the program:\n{out}"
        );
        assert!(
            out.contains("error[WJ0216]") && out.contains(".wj:1:4"),
            "{args:?} reports the error:\n{out}"
        );
    }
}

/// The fixes and the silent cases give one answer in both engines.
#[test]
fn renamed_and_shadowing_programs_print_the_same_in_both_engines() {
    let program = "use std::collections::HashMap as Table\nuse std::math::sqrt\n\nstruct HashMap {\n    n: int,\n}\n\nstruct D {\n    n: float,\n}\n\nimpl D {\n    fn sqrt(self) -> float {\n        sqrt(self.n) + 100.0\n    }\n}\n\nfn half(sqrt: float) -> float {\n    sqrt / 2.0\n}\n\nfn floor(x: float) -> float {\n    x + 0.25\n}\n\nfn main() {\n    let mut t: Table<string, int> = Table::new()\n    t.insert(\"a\", 1)\n    let own = HashMap { n: 7 }\n    let r = sqrt(16.0)\n    let sqrt = half(r)\n    println(\"${t.len()} ${own.n} ${r} ${sqrt} ${D { n: 9.0 }.sqrt()} ${floor(1.5)}\")\n}\n";
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), &[("main.wj", program)]);
    for engine in ["--interpret", "--compiled"] {
        let (ok, out) = wj(dir.path(), &["run", engine, "main.wj"]);
        assert!(
            ok && out.lines().any(|l| l == "1 7 4 2 103 1.75"),
            "{engine}:\n{out}"
        );
    }
}
