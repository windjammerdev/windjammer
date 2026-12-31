//! SPEC-INTR-009: the names a program uses without an import are one list (`resolve::always_available`). Every name on it
//! works in every engine, and the program's own declaration of any of them is the one that runs, in every engine.
#![cfg(any(
    not(any(
        feature = "parser_tests",
        feature = "analyzer_tests",
        feature = "codegen_tests",
        feature = "interpreter_tests",
        feature = "conformance_tests",
        feature = "integration_tests",
    )),
    feature = "conformance_tests",
))]

#[path = "common/scratch.rs"]
mod scratch;
use scratch::Scratch;
use std::process::{Command, Output, Stdio};
use windjammer::intrinsics::Intrinsic;
use windjammer::resolve::{always_available, is_always_available, Ns};

/// The lines a program has at the top of the function that calls the built-in name it is given.
type Inside<'a> = &'a dyn Fn(&str) -> String;

/// What one engine did with a program: its exit code, what it printed, and what it reported.
struct Ran {
    engine: &'static str,
    ok: bool,
    stdout: String,
    stderr: String,
}

impl Ran {
    fn of(engine: &'static str, out: Output) -> Self {
        Ran {
            engine,
            ok: out.status.success(),
            stdout: String::from_utf8_lossy(&out.stdout).to_string(),
            stderr: String::from_utf8_lossy(&out.stderr).to_string(),
        }
    }
}

/// `wj check`, `wj run --interpret` and `wj run --compiled` of the program `files` (`main.wj` first).
fn every_engine(name: &str, files: &[(&str, String)]) -> [Ran; 3] {
    let dir = Scratch::new(name);
    for (file, text) in files {
        std::fs::write(dir.path().join(file), text).unwrap();
    }
    [
        ("check", &["check"][..]),
        ("interpreted", &["run", "--interpret"]),
        ("compiled", &["run", "--compiled"]),
    ]
    .map(|(engine, args)| {
        let out = Command::new(env!("CARGO_BIN_EXE_wj"))
            .args(args)
            .arg("main.wj")
            .current_dir(dir.path())
            .env("NO_COLOR", "1")
            .stdin(Stdio::null())
            .output()
            .unwrap();
        Ran::of(engine, out)
    })
}

/// Every engine accepts the program, both running ones print `printed`.
#[track_caller]
fn assert_every_engine(name: &str, files: &[(&str, String)], printed: &str) {
    for ran in every_engine(name, files) {
        let shown = format!(
            "{}\n--- stdout\n{}\n--- stderr\n{}",
            ran.engine, ran.stdout, ran.stderr
        );
        assert!(ran.ok, "{shown}");
        if ran.engine != "check" {
            assert_eq!(ran.stdout, printed, "{shown}");
        }
    }
}

/// A use of each built-in that does nothing a program would notice. The walk below fails for a name of the list that has
/// no row here, so a name is not added to the list without a program that uses it in every engine.
const USES: &[(&str, &str)] = &[
    ("print", "print(\"\")"),
    ("println", "println(\"line\")"),
    ("eprint", "eprint(\"\")"),
    ("eprintln", "eprintln(\"\")"),
    ("format", "let _text = format(\"{}\", 1)"),
    ("panic", "if off { panic(\"stop\") }"),
    ("todo", "if off { todo(\"stop\") }"),
    ("unreachable", "if off { unreachable(\"stop\") }"),
    ("unimplemented", "if off { unimplemented(\"stop\") }"),
    ("assert", "assert(!off)"),
    ("assert_eq", "assert_eq(1, 1)"),
    ("assert_ne", "assert_ne(1, 2)"),
    ("debug", "let _seen = debug(1)"),
    ("dbg", "let _shown = dbg(1)"),
    ("drop", "drop([1, 2])"),
    ("Some", "let _some = Some(1)"),
    ("None", "let _none: Option<int> = None"),
    ("Ok", "let _ok: Result<int, string> = Ok(1)"),
    ("Err", "let _err: Result<int, string> = Err(\"e\")"),
    ("assert_gt", "assert_gt(2, 1)"),
    ("assert_lt", "assert_lt(1, 2)"),
    ("assert_ge", "assert_ge(2, 2)"),
    ("assert_le", "assert_le(2, 2)"),
    ("assert_approx_eq", "assert_approx_eq(1.0, 1.0, 0.1)"),
    ("assert_in_range", "assert_in_range(2, 1, 3)"),
    ("assert_some", "assert_some(Some(1))"),
    (
        "assert_none",
        "let none: Option<int> = None\n    assert_none(none)",
    ),
    (
        "assert_ok",
        "let ok: Result<int, string> = Ok(1)\n    assert_ok(ok)",
    ),
    (
        "assert_err",
        "let err: Result<int, string> = Err(\"e\")\n    assert_err(err)",
    ),
    ("assert_contains", "assert_contains(\"abc\", \"b\")"),
    ("assert_starts_with", "assert_starts_with(\"abc\", \"a\")"),
    ("assert_ends_with", "assert_ends_with(\"abc\", \"c\")"),
    (
        "assert_empty",
        "let empty: Vec<int> = []\n    assert_empty(empty)",
    ),
    ("assert_not_empty", "assert_not_empty([1])"),
    ("assert_length", "assert_length([1, 2], 2)"),
    (
        "Vec",
        "let mut list: Vec<int> = Vec::new()\n    list.push(1)",
    ),
    ("Option", "let _option: Option<int> = Option::Some(1)"),
    ("Result", "let _result: Result<int, string> = Result::Ok(1)"),
    ("Box", "let _box: Box<int> = Box::new(1)"),
    (
        "HashMap",
        "let mut map: HashMap<string, int> = HashMap::new()\n    map.insert(\"a\", 1)",
    ),
    (
        "HashSet",
        "let mut set: HashSet<int> = HashSet::new()\n    set.insert(1)",
    ),
];

fn built_in_use(name: &str) -> &'static str {
    let row = USES.iter().find(|(n, _)| *n == name);
    row.unwrap_or_else(|| panic!("`{name}` is always available: add a program that uses it"))
        .1
}

/// `pub fn use_it(off: bool)` that uses each of `names` as the built-in.
fn uses_built_ins(names: &[&str]) -> String {
    let body: Vec<&str> = names.iter().map(|n| built_in_use(n)).collect();
    format!(
        "pub fn use_it(off: bool) {{\n    {}\n}}\n",
        body.join("\n    ")
    )
}

/// The function names on the list. (`None` is a value: a program declares it as a constant.)
fn functions() -> Vec<&'static str> {
    let mut names = always_available(Ns::Value);
    names.retain(|n| *n != "None");
    names
}

/// `pub fn` for each of `names`, each returning its argument plus its own offset, so a call of another one is seen.
fn own_functions(names: &[&str]) -> String {
    let one = |(i, n): (usize, &&str)| format!("pub fn {n}(a: int) -> int {{ a + {i} }}\n");
    names.iter().enumerate().map(one).collect()
}

/// Statements that show what a call of each of `names` returns, and the lines they print.
fn show_calls(names: &[&str]) -> (String, String) {
    let calls = names
        .iter()
        .map(|n| format!("    out::show(\"{n}\", {n}(1000))\n"));
    let printed = names
        .iter()
        .enumerate()
        .map(|(i, n)| format!("{n}={}\n", 1000 + i));
    (calls.collect(), printed.collect())
}

/// The built-in `println`, in a module of its own.
const OUT: &str = "mod out {\n    pub fn show(name: string, n: int) {\n        println(\"${name}=${n}\")\n    }\n}\n";

/// A program where `import` (at the top of the file) or `body` (inside `main`) brings in the functions `own.wj` declares.
fn imported(name: &str, import: impl Fn(&str) -> String, body: impl Fn(&str) -> String) {
    let names = functions();
    let (calls, printed) = show_calls(&names);
    let line = |f: &dyn Fn(&str) -> String| names.iter().map(|n| f(n)).collect::<String>();
    let main = format!(
        "mod own\n{}{OUT}fn main() {{\n{}{calls}}}\n",
        line(&import),
        line(&body)
    );
    let files = [("main.wj", main), ("own.wj", own_functions(&names))];
    assert_every_engine(name, &files, &printed);
}

#[test]
fn every_name_on_the_list_works_without_an_import_in_every_engine() {
    let names = [always_available(Ns::Value), always_available(Ns::Type)].concat();
    let main = format!(
        "{}fn main() {{\n    use_it(false)\n}}\n",
        uses_built_ins(&names)
    );
    assert_every_engine("always_available_used", &[("main.wj", main)], "line\n");
}

#[test]
fn every_entry_of_the_intrinsic_registry_a_plain_call_names_is_on_the_list() {
    for intrinsic in Intrinsic::ALL.into_iter().filter(|i| !i.makes_list()) {
        let name = intrinsic.call_name();
        assert!(is_always_available(name, Ns::Value), "{name}");
    }
    assert!(
        !is_always_available("vec", Ns::Value),
        "`vec(1, 2)` is no call: only `vec![..]` is built in"
    );
    assert!(!is_always_available("sqrt", Ns::Value) && !is_always_available("BTreeMap", Ns::Type));
}

#[test]
fn an_own_function_with_any_name_of_the_list_is_the_one_called_in_every_engine() {
    let names = functions();
    let (calls, printed) = show_calls(&names);
    let main = format!("{OUT}{}fn main() {{\n{calls}}}\n", own_functions(&names));
    assert_every_engine("always_available_own", &[("main.wj", main)], &printed);
}

#[test]
fn an_own_constant_named_none_is_the_one_read_in_every_engine() {
    let main = "const None: int = 3\nfn main() {\n    println(\"${None + 1}\")\n}\n".to_string();
    assert_every_engine("always_available_none", &[("main.wj", main)], "4\n");
}

#[test]
fn an_own_type_with_any_name_of_the_list_is_the_one_used_in_every_engine() {
    let names = always_available(Ns::Type);
    let own = |n: &str| {
        format!(
            "struct {n} {{ size: int }}\nimpl {n} {{\n    fn sized(size: int) -> {n} {{ {n} {{ size: size }} }}\n    \
             fn twice(self) -> int {{ self.size * 2 }}\n}}\nfn grow_{n}(x: {n}) -> {n} {{ {n}::sized(x.size + 1) }}\n"
        )
    };
    let show = |n: &str| {
        format!("    let made: {n} = grow_{n}({n}::sized(20))\n    println(\"{n}=${{made.twice()}}\")\n")
    };
    let items: String = names.iter().map(|n| own(n)).collect();
    let body: String = names.iter().map(|n| show(n)).collect();
    let main = format!("{items}fn main() {{\n{body}}}\n");
    let printed: String = names.iter().map(|n| format!("{n}=42\n")).collect();
    assert_every_engine("always_available_types", &[("main.wj", main)], &printed);
}

/// The import std's `HashMap` and `HashSet` get in the generated Rust is for the files that mean std's.
#[test]
fn an_own_hash_map_stops_the_automatic_import_where_it_is_in_scope() {
    let own = "pub struct HashMap { pub n: int }\nimpl HashMap {\n    pub fn new(n: int) -> HashMap { HashMap { n: n } }\n    \
               pub fn get(self, k: int) -> int { self.n + k }\n}\npub struct Real { pub n: int }\n";
    let use_own = "    let own = HashMap::new(40)\n    println(\"${own.get(2)}\")\n";
    let program = |import: &str| format!("mod own\n{import}\nfn main() {{\n{use_own}}}\n");
    for (name, import) in [
        ("own_map_named", "use crate::own::HashMap"),
        ("own_map_group", "use crate::own::{HashMap, Real}"),
        ("own_map_glob", "use crate::own::*"),
    ] {
        let files = [("main.wj", program(import)), ("own.wj", own.to_string())];
        assert_every_engine(name, &files, "42\n");
    }
    let here = format!("{own}fn main() {{\n{use_own}}}\n");
    assert_every_engine("own_map_here", &[("main.wj", here)], "42\n");
    // renamed on import: the name is std's here
    let std_map = "    let mut m: HashMap<string, int> = HashMap::new()\n    m.insert(\"a\", 2)\n    println(\"${m.len()}\")\n";
    let renamed = format!("mod own\nuse crate::own::HashMap as Mine\nfn main() {{\n    let mine = Mine::made(40)\n    println(\"${{mine.first()}}\")\n{std_map}}}\n");
    let plain = "pub struct HashMap { pub n: int }\nimpl HashMap {\n    pub fn made(n: int) -> HashMap { HashMap { n: n } }\n    pub fn first(self) -> int { self.n }\n}\n".to_string();
    assert_every_engine(
        "own_map_renamed",
        &[("main.wj", renamed), ("own.wj", plain)],
        "40\n1\n",
    );
}

#[test]
fn an_own_function_imported_by_name_is_the_one_called_in_every_engine() {
    imported(
        "always_available_named",
        |n| format!("use crate::own::{n}\n"),
        |_| String::new(),
    );
}

#[test]
fn an_own_function_imported_with_a_glob_is_the_one_called_in_every_engine() {
    let first = functions()[0];
    let once = |n: &str| {
        if n == first {
            "use crate::own::*\n".to_string()
        } else {
            String::new()
        }
    };
    imported("always_available_glob", once, |_| String::new());
}

#[test]
fn an_own_function_imported_inside_a_body_is_the_one_called_in_every_engine() {
    imported(
        "always_available_body",
        |_| String::new(),
        |n| format!("    use crate::own::{n}\n"),
    );
}

#[test]
fn a_function_renamed_to_a_name_of_the_list_is_the_one_called_in_every_engine() {
    let names = functions();
    let (calls, printed) = show_calls(&names);
    let renamed: Vec<String> = names.iter().map(|n| format!("my_{n}")).collect();
    let imports: String = names
        .iter()
        .map(|n| format!("use crate::own::my_{n} as {n}\n"))
        .collect();
    let main = format!("mod own\n{imports}{OUT}fn main() {{\n{calls}}}\n");
    let own = own_functions(&renamed.iter().map(String::as_str).collect::<Vec<_>>());
    assert_every_engine(
        "always_available_renamed_to",
        &[("main.wj", main), ("own.wj", own)],
        &printed,
    );
}

/// The other files and modules of a package keep the built-ins the root module has taken over.
#[test]
fn a_module_that_declares_and_imports_nothing_keeps_the_built_ins() {
    let names = functions();
    let types = always_available(Ns::Type);
    let all = [names.clone(), types.clone()].concat();
    let (calls, printed) = show_calls(&names);
    let own_types: String = types
        .iter()
        .map(|n| format!("pub struct {n} {{ pub size: int }}\n"))
        .collect();
    let user = uses_built_ins(&all);
    let own = format!("{}{own_types}", own_functions(&names));

    let main = format!("mod user\n{OUT}{own}fn main() {{\n    user::use_it(false)\n{calls}}}\n");
    let files = [("main.wj", main), ("user.wj", user.clone())];
    assert_every_engine(
        "always_available_root_own",
        &files,
        &format!("line\n{printed}"),
    );

    let calls = calls.replace(", ", ", own::");
    let main =
        format!("mod own {{\n{own}}}\n{OUT}{user}fn main() {{\n    use_it(false)\n{calls}}}\n");
    assert_every_engine(
        "always_available_inline_own",
        &[("main.wj", main)],
        &format!("line\n{printed}"),
    );
}

/// Importing std's own `HashMap` takes nothing over: the package's other files are generated as if no file named it.
#[test]
fn an_import_of_the_built_in_type_changes_no_other_file() {
    let dir = Scratch::new("always_available_std_import");
    let user = "use std::collections::HashMap\npub fn count() -> int {\n    let m: HashMap<string, int> = HashMap::new()\n    m.len() as int\n}\n";
    let src = dir.path().join("src");
    std::fs::create_dir(&src).unwrap();
    std::fs::write(src.join("user.wj"), user).unwrap();
    std::fs::write(src.join("other.wj"), "pub fn two() -> int { 2 }\n").unwrap();
    std::fs::write(src.join("mod.wj"), "pub mod user\npub mod other\n").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_wj"))
        .args(["build", "src/mod.wj", "--no-cargo", "-o", "out"])
        .current_dir(dir.path())
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let other = std::fs::read_to_string(dir.path().join("out/other.rs")).unwrap();
    assert!(!other.contains("Hash"), "{other}");
}

/// A local or a parameter is the program's own name too. (Not the constructors:
/// `Some` in a `let` is a pattern.)
#[test]
fn a_local_or_a_parameter_with_a_name_of_the_list_is_the_one_called_in_every_engine() {
    let mut names = functions();
    names.retain(|n| n.starts_with(char::is_lowercase));
    let (calls, printed) = show_calls(&names);
    let lets: String = names
        .iter()
        .enumerate()
        .map(|(i, n)| format!("    let {n} = |a: int| a + {i}\n"))
        .collect();
    let params: String = names
        .iter()
        .map(|n| format!("fn call_{n}({n}: fn(int) -> int) -> int {{ {n}(1) }}\n"))
        .collect();
    let through: String = names
        .iter()
        .map(|n| format!("    out::show(\"{n}\", call_{n}(ten))\n"))
        .collect();
    let main = format!(
        "{OUT}fn ten(a: int) -> int {{ a * 10 }}\n{params}fn locals() {{\n{lets}{calls}}}\nfn main() {{\n    locals()\n{through}}}\n"
    );
    let tens: String = names.iter().map(|n| format!("{n}=10\n")).collect();
    assert_every_engine(
        "always_available_local",
        &[("main.wj", main)],
        &format!("{printed}{tens}"),
    );
}

/// The own function decides the types of a call too: an `i32` parameter makes the literal and the local `i32`, and a call
/// at the end of a function or of a `match` arm is its value. Asked for the built-ins that give no value, however the
/// function gets into scope.
#[test]
fn a_call_of_an_own_function_is_typed_by_its_declaration() {
    let mut names = functions();
    names
        .retain(|n| Intrinsic::from_call_name(n).is_some_and(|b| b.returns_unit() || b.diverges()));
    let lines = |f: &dyn Fn(&str) -> String| names.iter().map(|n| f(n)).collect::<String>();
    let declared =
        |prefix: &str| lines(&|n| format!("pub fn {prefix}{n}(a: i32) -> i32 {{ a + 1 }}\n"));
    let printed = lines(&|n| format!("{n}=11\n"));
    let program = |top: String, inside: Inside| {
        let calls = lines(&|n| {
            let import = inside(n);
            format!(
                "fn tail_{n}(a: i32) -> i32 {{\n{import}    {n}(a)\n}}\n\
                 fn arm_{n}(o: Option<i32>) -> i32 {{\n{import}    match o {{\n        Some(x) => {n}(x),\n        \
                 None => 0,\n    }}\n}}\n\
                 fn sum_{n}() -> int {{\n{import}    let x = 3\n    \
                 let list: Vec<i32> = [{n}(x), tail_{n}(2), arm_{n}(Some(3))]\n    \
                 (list[0] + list[1] + list[2]) as int\n}}\n"
            )
        });
        let show = lines(&|n| format!("    out::show(\"{n}\", sum_{n}())\n"));
        format!("{top}{OUT}{calls}fn main() {{\n{show}}}\n")
    };
    let nowhere = |_: &str| String::new();
    let here = [("main.wj", program(declared(""), &nowhere))];
    assert_every_engine("always_available_typed", &here, &printed);

    let named = lines(&|n| format!("use crate::own::{n}\n"));
    let inside = |n: &str| format!("    use crate::own::{n}\n");
    let glob_inside = |_: &str| "    use crate::own::*\n".to_string();
    let forms: [(&str, String, Inside); 4] = [
        (
            "always_available_typed_named",
            format!("mod own\n{named}"),
            &nowhere,
        ),
        (
            "always_available_typed_glob",
            "mod own\nuse crate::own::*\n".to_string(),
            &nowhere,
        ),
        (
            "always_available_typed_body",
            "mod own\n".to_string(),
            &inside,
        ),
        (
            "always_available_typed_body_glob",
            "mod own\n".to_string(),
            &glob_inside,
        ),
    ];
    for (name, top, inside) in forms {
        let files = [("main.wj", program(top, inside)), ("own.wj", declared(""))];
        assert_every_engine(name, &files, &printed);
    }
    let renamed = lines(&|n| format!("use crate::own::my_{n} as {n}\n"));
    let renamed_inside = |n: &str| format!("    use crate::own::my_{n} as {n}\n");
    let forms: [(&str, String, Inside); 2] = [
        (
            "always_available_typed_renamed",
            format!("mod own\n{renamed}"),
            &nowhere,
        ),
        (
            "always_available_typed_body_renamed",
            "mod own\n".to_string(),
            &renamed_inside,
        ),
    ];
    for (name, top, inside) in forms {
        let files = [
            ("main.wj", program(top, inside)),
            ("own.wj", declared("my_")),
        ];
        assert_every_engine(name, &files, &printed);
    }
}

/// The integers of a list passed to an own function take the width its parameter declares. No conversion at the call can
/// mend a list of another width, so this shows which declaration the number types of the calling function came from.
#[test]
fn a_list_passed_to_an_own_function_has_the_width_its_parameter_declares() {
    let mut names = functions();
    names
        .retain(|n| Intrinsic::from_call_name(n).is_some_and(|b| b.returns_unit() || b.diverges()));
    let lines = |f: &dyn Fn(&str) -> String| names.iter().map(|n| f(n)).collect::<String>();
    let declared = |prefix: &str| {
        lines(&|n| format!("pub fn {prefix}{n}(a: Vec<i32>) -> i32 {{\n    a[0] + a[1]\n}}\n"))
    };
    let printed = lines(&|n| format!("{n}=7\n"));
    let program = |top: String, inside: Inside| {
        let calls = lines(&|n| {
            let import = inside(n);
            format!(
                "fn sum_{n}() -> int {{\n{import}    let list = [3, 4]\n    {n}(list) as int\n}}\n"
            )
        });
        let show = lines(&|n| format!("    out::show(\"{n}\", sum_{n}())\n"));
        format!("{top}{OUT}{calls}fn main() {{\n{show}}}\n")
    };
    let nowhere = |_: &str| String::new();
    let here = [("main.wj", program(declared(""), &nowhere))];
    assert_every_engine("always_available_width", &here, &printed);

    let named = lines(&|n| format!("use crate::own::{n}\n"));
    let renamed = lines(&|n| format!("use crate::own::my_{n} as {n}\n"));
    let inside = |n: &str| format!("    use crate::own::{n}\n");
    let renamed_inside = |n: &str| format!("    use crate::own::my_{n} as {n}\n");
    let glob_inside = |_: &str| "    use crate::own::*\n".to_string();
    let forms: [(&str, &str, &str, Inside); 6] = [
        ("named", &named, "", &nowhere),
        ("glob", "use crate::own::*\n", "", &nowhere),
        ("body", "", "", &inside),
        ("body_glob", "", "", &glob_inside),
        ("renamed", &renamed, "my_", &nowhere),
        ("renamed_body", "", "my_", &renamed_inside),
    ];
    for (form, top, prefix, inside) in forms {
        let files = [
            ("main.wj", program(format!("mod own\n{top}"), inside)),
            ("own.wj", declared(prefix)),
        ];
        assert_every_engine(&format!("always_available_width_{form}"), &files, &printed);
    }
}

/// A module's own `println` does not make the built-in one, called where it is not in scope, a function that takes an
/// `int`, or one that gives a value.
#[test]
fn a_built_in_keeps_its_types_beside_another_modules_own_function() {
    let main = "mod m {\n    pub fn println(a: int) -> int { a * 10 }\n    pub fn go() -> int { println(4) }\n}\n\
                fn store(x: int) {\n    let mut set: HashSet<int> = HashSet::new()\n    match x {\n        1 => set.insert(x),\n        \
                _ => println(\"none\"),\n    }\n}\nfn main() {\n    println(\"end\")\n}\n";
    let [check, ..] = every_engine("always_available_beside", &[("main.wj", main.to_string())]);
    let shown = format!("{}{}", check.stdout, check.stderr);
    assert!(
        !check.ok && shown.contains("arms of different types"),
        "{shown}"
    );
    let main = main.replace("1 => set.insert(x),", "1 => println(\"one\"),");
    assert_every_engine("always_available_beside_ok", &[("main.wj", main)], "end\n");
}

/// The same `match` with the program's own `println`, which gives the `bool` that `insert` gives: the arms have one type.
#[test]
fn an_own_function_named_like_a_print_may_be_an_arm_beside_a_value() {
    let store = "fn store(x: int) {\n    let mut set: HashSet<int> = HashSet::new()\n    match x {\n        1 => set.insert(x),\n        \
                 _ => println(x),\n    }\n}\nfn main() {\n    store(2)\n}\n";
    let own = |name: &str| format!("pub fn {name}(a: int) -> bool {{ a > 1 }}\n");
    let mut programs = vec![(String::new(), own("println"))];
    for (import, declared) in [
        ("use crate::own::println", "println"),
        ("use crate::own::*", "println"),
        ("use crate::own::shout as println", "shout"),
    ] {
        programs.push((format!("mod own\n{import}\n"), own(declared)));
    }
    for (import, own) in programs {
        let files = match import.is_empty() {
            true => vec![("main.wj", format!("{own}{store}"))],
            false => vec![("main.wj", format!("{import}{store}")), ("own.wj", own)],
        };
        let [check, ..] = every_engine("own_print_arm", &files);
        let shown = format!("{}{}", check.stdout, check.stderr);
        assert!(!shown.contains("arms of different types"), "{shown}");
    }
}

#[test]
fn a_method_a_variant_or_a_module_with_such_a_name_replaces_nothing() {
    let main = "struct P { n: int }\nimpl P {\n    fn println(self) -> int { self.n }\n    fn drop_one(self) -> int { self.n - 1 }\n}\n\
                enum Shape { Box(int), None, print(int) }\nmod Vec {\n    pub fn two() -> int { 2 }\n}\nmod format {\n    pub fn three() -> int { 3 }\n}\nfn main() {\n    let p = P { n: 1 }\n    \
                let s = Shape::Box(3)\n    let n = match s { Shape::Box(b) => b, Shape::print(b) => b, Shape::None => 0 }\n    \
                println(\"${p.println()} ${n} ${Vec::two()} ${format::three()}\")\n}\n";
    assert_every_engine(
        "always_available_members",
        &[("main.wj", main.to_string())],
        "1 3 2 3\n",
    );
}
