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

//! WJ0215: a program definition that clashes with a name a module-level std glob brings in (`use std::math::*` and a
//! `fn sqrt` of the same module) is an error in every engine. Before, the resolver silently took the program's item, so
//! which `sqrt` a call meant depended on a rule the reader could not see in the file.
//!
//! WJ0215 too for a name the program uses that two module-level globs offer (two program globs, two std globs, or one of
//! each): it is reported at the use. A name two globs offer that the program never uses is fine.
//!
//! The rules live in the shared resolver (`resolve::std_glob_clashes`, `resolve::glob_use_clashes`) and are reported by
//! the std path check, so `wj check`, `wj build` (every backend) and `wj run --interpret` stop on the same diagnostic.
//!
//! Controls:
//! - the same program without the glob compiles;
//! - two globs offering a name the program does not use compile;
//! - an explicit named import (`use std::math::sqrt`) next to a local `sqrt` is not this rule: an explicit import is not
//!   a glob, and today the resolver takes the program's item for it, as it did before (this test pins that rule);
//! - a glob in a function body is not judged (the body is its own innermost scope).

use std::fs;
use std::path::Path;
use std::process::Command;

const WJ: &str = env!("CARGO_BIN_EXE_wj");

const FN_CLASH: &str = "use std::math::*\n\nfn sqrt(x: float) -> float {\n    x\n}\n\nfn main() {\n    println(\"${sqrt(4.0)}\")\n}\n";
const STRUCT_CLASH: &str = "use std::json::*\n\nstruct Value {\n    z: int,\n}\n\nfn main() {\n    let v = Value { z: 1 }\n    println(\"${v.z}\")\n}\n";

fn wj(dir: &Path, args: &[&str]) -> (bool, String) {
    let o = Command::new(WJ)
        .args(args)
        .current_dir(dir)
        .env("NO_COLOR", "1")
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    (
        o.status.success(),
        format!(
            "{}{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        ),
    )
}

fn lone(source: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("main.wj"), source).unwrap();
    dir
}

/// `at` is where the clash is reported (the program's definition, or the use two globs offer a name to); `names` are the
/// paths the diagnostic names (the std path, and each glob's candidate).
fn assert_refused(what: &str, (ok, out): (bool, String), at: &str, names: &[&str]) {
    assert!(!ok, "{what} must refuse the clash:\n{out}");
    assert!(
        out.contains("error[WJ0215]"),
        "{what} reports the error:\n{out}"
    );
    assert!(out.contains(at), "{what} names the place ({at}):\n{out}");
    for name in names {
        assert!(out.contains(name), "{what} names `{name}`:\n{out}");
    }
}

#[test]
fn a_function_clashing_with_a_std_glob_fails_check() {
    let dir = lone(FN_CLASH);
    assert_refused(
        "wj check",
        wj(dir.path(), &["check", "main.wj"]),
        "main.wj:3",
        &["std::math::sqrt"],
    );
}

#[test]
fn a_struct_clashing_with_a_std_glob_fails_check() {
    let dir = lone(STRUCT_CLASH);
    assert_refused(
        "wj check",
        wj(dir.path(), &["check", "main.wj"]),
        "main.wj:3",
        &["std::json::Value"],
    );
}

#[test]
fn the_clash_fails_wj_build_before_anything_is_generated() {
    for (name, src, std_path) in [
        ("fn", FN_CLASH, "std::math::sqrt"),
        ("struct", STRUCT_CLASH, "std::json::Value"),
    ] {
        let dir = lone(src);
        let res = wj(dir.path(), &["build", "main.wj", "-o", "out", "--no-cargo"]);
        assert_refused(&format!("wj build ({name})"), res, "main.wj:3", &[std_path]);
        assert!(
            !dir.path().join("out").join("main.rs").exists(),
            "{name}: nothing is generated"
        );
    }
}

#[test]
fn the_interpreter_refuses_the_clash_too() {
    let dir = lone(FN_CLASH);
    let (ok, out) = wj(dir.path(), &["run", "--interpret", "--no-lint", "main.wj"]);
    assert!(
        !ok && !out.contains("\n4\n") && !out.starts_with('4'),
        "the interpreter runs only what the checker accepts:\n{out}"
    );
    assert!(out.contains("WJ0215"), "{out}");
}

#[test]
fn a_clash_in_a_project_module_names_that_file() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("wj.toml"),
        "[package]\nname = \"clash\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    fs::create_dir_all(dir.path().join("src")).unwrap();
    fs::write(
        dir.path().join("src/main.wj"),
        "mod server\n\nfn main() {\n    server::start()\n}\n",
    )
    .unwrap();
    fs::write(
        dir.path().join("src/server.wj"),
        "use std::http::*\n\npub fn serve(port: int) -> int {\n    port\n}\n\npub fn start() {\n    println(\"${serve(8080)}\")\n}\n",
    )
    .unwrap();
    assert_refused(
        "wj check",
        wj(dir.path(), &["check"]),
        "server.wj:3",
        &["std::http::serve"],
    );
}

/// Two globs offer the used `sqrt` (a program glob and a std glob): reported at the use, naming both.
#[test]
fn a_name_another_program_glob_brings_in_clashes_too() {
    let src = "mod shapes {\n    pub fn sqrt(x: float) -> float {\n        x\n    }\n}\n\nuse shapes::*\nuse std::math::*\n\nfn main() {\n    println(\"${sqrt(4.0)}\")\n}\n";
    let dir = lone(src);
    assert_refused(
        "wj check",
        wj(dir.path(), &["check", "main.wj"]),
        "main.wj:11",
        &["shapes::sqrt", "std::math::sqrt"],
    );
}

#[test]
fn control_without_the_glob_compiles() {
    for src in [FN_CLASH, STRUCT_CLASH] {
        let dir = lone(&src.replacen("use std::math::*\n\n", "", 1).replacen(
            "use std::json::*\n\n",
            "",
            1,
        ));
        let (ok, out) = wj(dir.path(), &["check", "main.wj"]);
        assert!(ok && !out.contains("WJ0215"), "{out}");
        let (ok, out) = wj(dir.path(), &["build", "main.wj", "-o", "out", "--no-cargo"]);
        assert!(ok && !out.contains("WJ0215"), "{out}");
    }
}

#[test]
fn control_a_glob_with_no_clashing_name_compiles() {
    let dir = lone("use std::math::*\n\nfn area(r: float) -> float {\n    PI * pow(r, 2.0)\n}\n\nfn main() {\n    println(\"${area(1.0)}\")\n}\n");
    let (ok, out) = wj(dir.path(), &["check", "main.wj"]);
    assert!(ok && !out.contains("WJ0215"), "{out}");
}

/// An outside glob never brings in a prelude name, so a program definition of one is no clash (must fail at fa736789).
#[test]
fn control_a_prelude_type_named_like_a_std_glob_item_compiles() {
    let dir = lone("use std::time::*\n\nstruct Duration {\n    ms: int,\n}\n\nfn main() {\n    let d = Duration { ms: 1 }\n    println(\"${d.ms}\")\n}\n");
    let (ok, out) = wj(dir.path(), &["check", "main.wj"]);
    assert!(ok && !out.contains("WJ0215"), "{out}");
}

/// `std::time` declares `format`, a prelude name: its glob never brings `format` in, so a local `fn format` does not
/// clash. (`std::io`, used here before, is no longer a module a program may glob, and declared no `println` to clash.)
#[test]
fn control_a_prelude_function_named_like_a_std_glob_item_compiles() {
    let dir = lone(
        "use std::time::*\n\nfn format(s: string) -> string {\n    s\n}\n\nfn main() {\n    println(format(\"x\"))\n}\n",
    );
    let (ok, out) = wj(dir.path(), &["check", "main.wj"]);
    assert!(ok && !out.contains("WJ0215"), "{out}");
}

/// An explicit named import is not a glob: `use std::math::sqrt` next to a local `fn sqrt` follows the existing rule,
/// which takes the program's item and reports nothing here.
#[test]
fn control_an_explicit_named_import_keeps_the_existing_rule() {
    let dir = lone(&FN_CLASH.replacen("use std::math::*", "use std::math::sqrt", 1));
    let (ok, out) = wj(dir.path(), &["check", "main.wj"]);
    assert!(ok && !out.contains("WJ0215"), "{out}");
}

/// An explicit named import next to the glob binds the name explicitly, so the glob brings in nothing of that name.
#[test]
fn control_a_named_import_of_a_program_item_over_a_std_glob_compiles() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("models.wj"),
        "pub struct Value {\n    pub z: int,\n}\n",
    )
    .unwrap();
    fs::write(
        dir.path().join("main.wj"),
        "mod models\nuse models::Value\nuse std::json::*\n\nfn main() {\n    let v = Value { z: 1 }\n    println(\"${v.z}\")\n}\n",
    )
    .unwrap();
    let (ok, out) = wj(dir.path(), &["check", "main.wj"]);
    assert!(ok && !out.contains("WJ0215"), "{out}");
}

#[test]
fn control_a_glob_in_a_function_body_is_not_judged() {
    let dir = lone("fn sqrt(x: float) -> float {\n    x\n}\n\nfn main() {\n    use std::math::*\n    println(\"${PI}\")\n}\n");
    let (_, out) = wj(dir.path(), &["check", "main.wj"]);
    assert!(!out.contains("WJ0215"), "{out}");
}

const TWO_PROGRAM_GLOBS: &str = "mod a {\n    pub fn pick() -> int {\n        1\n    }\n}\n\nmod b {\n    pub fn pick() -> int {\n        2\n    }\n}\n\nuse a::*\nuse b::*\n\nfn main() {\n    println(\"${pick()}\")\n}\n";
const TWO_STD_GLOBS: &str = "use std::strings::*\nuse std::regex::*\n\nfn main() {\n    let parts = split(\"a,b\", \",\")\n    println(\"${parts.len()}\")\n}\n";

/// Both checks a program that two globs offer a used name to must fail: `wj check`, and `wj run --interpret`, which
/// must not run it either.
fn assert_use_refused(src: &str, at: &str, names: &[&str]) {
    let dir = lone(src);
    assert_refused("wj check", wj(dir.path(), &["check", "main.wj"]), at, names);
    let (ok, out) = wj(dir.path(), &["run", "--interpret", "--no-lint", "main.wj"]);
    assert!(
        !ok && out.contains("error[WJ0215]"),
        "the interpreter refuses it too:\n{out}"
    );
}

/// Two program globs offer the `pick` the program calls: which one it means is not written anywhere, so the use is an
/// error (must fail at 3872470d: the resolver's `Res::Ambiguous` was only a shadow-mode count).
#[test]
fn two_program_globs_offering_a_used_name_are_refused() {
    assert_use_refused(TWO_PROGRAM_GLOBS, "main.wj:17", &["a::pick", "b::pick"]);
}

/// `std::strings` and `std::regex` both declare `split`: with both globbed, a call of `split` is an error (must fail at
/// 3872470d: a std glob's name was never a candidate, so the last glob silently won).
#[test]
fn two_std_globs_offering_a_used_name_are_refused() {
    assert_use_refused(
        TWO_STD_GLOBS,
        "main.wj:5",
        &["std::strings::split", "std::regex::split"],
    );
}

/// Two globs that offer the same name are fine while the program does not use it: program + program, std + std and
/// program + std (the last must fail at 3872470d, which judged the program glob's definition, not a use).
#[test]
fn control_two_globs_offering_an_unused_name_compile() {
    let program_and_std = "mod shapes {\n    pub fn sqrt(x: float) -> float {\n        x\n    }\n}\n\nuse shapes::*\nuse std::math::*\n\nfn main() {\n    println(\"${PI}\")\n}\n";
    for (shape, src) in [
        (
            "program + program",
            TWO_PROGRAM_GLOBS.replace("${pick()}", "ok"),
        ),
        (
            "std + std",
            TWO_STD_GLOBS.replace("split(\"a,b\", \",\")", "vec![1, 2]"),
        ),
        ("program + std", program_and_std.to_string()),
    ] {
        let dir = lone(&src);
        let (ok, out) = wj(dir.path(), &["check", "main.wj"]);
        assert!(ok && !out.contains("WJ0215"), "{shape}: wj check:\n{out}");
        let (ok, out) = wj(dir.path(), &["build", "main.wj", "-o", "out", "--no-cargo"]);
        assert!(ok && !out.contains("WJ0215"), "{shape}: wj build:\n{out}");
    }
}

/// A struct literal and a type annotation are uses too: `models::*` and `std::json::*` both offer `Value` (must fail at
/// 0ebd8643, which recorded only calls and value paths, so the interpreter silently took `models::Value`).
#[test]
fn a_type_two_globs_offer_is_refused_where_it_is_written() {
    let literal = "mod models {\n    pub struct Value {\n        pub n: int,\n    }\n}\n\nuse models::*\nuse std::json::*\n\nfn main() {\n    let v = Value { n: 1 }\n    println(\"${v.n}\")\n}\n";
    assert_use_refused(
        literal,
        "main.wj:11",
        &["models::Value", "std::json::Value"],
    );
    let annotation = "mod models {\n    pub struct Value {\n        pub n: int,\n    }\n\n    pub fn make() -> Value {\n        Value { n: 1 }\n    }\n}\n\nuse models::*\nuse std::json::*\n\nfn show(v: Value) {\n    println(\"${v.n}\")\n}\n\nfn main() {\n    show(make())\n}\n";
    assert_use_refused(
        annotation,
        "main.wj:14",
        &["models::Value", "std::json::Value"],
    );
}

/// A variant written in a pattern is a use: `Color::*` and `Shade::*` both offer `Red` (must fail at 0ebd8643).
#[test]
fn a_variant_two_globs_offer_is_refused_in_a_pattern() {
    let src = "mod paint {\n    pub enum Color {\n        Red(int),\n        Blue,\n    }\n\n    pub enum Shade {\n        Red(int),\n        Pale,\n    }\n}\n\nuse paint::Color::*\nuse paint::Shade::*\nuse paint::Color\n\nfn name(c: Color) -> string {\n    match c {\n        Red(n) => \"red ${n}\",\n        _ => \"other\",\n    }\n}\n\nfn main() {\n    println(name(Color::Blue))\n}\n";
    assert_use_refused(
        src,
        "main.wj:19",
        &["paint::Color::Red", "paint::Shade::Red"],
    );
}

/// `std::time` declares `Instant` only as a type, so it offers nothing for a call of a function named `Instant`: the
/// program glob's function is the only candidate (must fail at 0ebd8643, which matched std names in either namespace).
#[test]
fn control_a_std_type_does_not_clash_with_a_value_use_of_its_name() {
    let dir = lone("mod units {\n    pub fn Instant() -> int {\n        7\n    }\n}\n\nuse units::*\nuse std::time::*\n\nfn main() {\n    println(\"${Instant()}\")\n}\n");
    let (ok, out) = wj(dir.path(), &["check", "main.wj"]);
    assert!(ok && !out.contains("WJ0215"), "{out}");
}

/// `std::time` declares `format`, a prelude name, which its glob never brings in: next to a program glob that offers
/// `format`, a call of it has one candidate and compiles.
#[test]
fn control_a_prelude_name_a_std_glob_declares_is_not_offered_by_it() {
    let dir = lone("mod text {\n    pub fn format(s: string) -> string {\n        s\n    }\n}\n\nuse text::*\nuse std::time::*\n\nfn main() {\n    println(format(\"x\"))\n}\n");
    let (ok, out) = wj(dir.path(), &["check", "main.wj"]);
    assert!(ok && !out.contains("WJ0215"), "{out}");
}

/// The std type table also lists `io`'s functions and `time`'s constant `UNIX_EPOCH`: they are values, so a value use two
/// globs offer them to is refused (must fail at 2aeb709d, which took every name of that table for a type and dropped
/// them for a value use, so `read_to_string` silently meant `std::fs`'s).
#[test]
fn a_function_or_constant_the_std_type_table_lists_is_still_a_value() {
    let function = "use std::fs::*\nuse std::io::*\n\nfn main() {\n    let s = read_to_string(\"x.txt\")\n    println(\"${s.is_ok()}\")\n}\n";
    assert_use_refused(
        function,
        "main.wj:5",
        &["std::fs::read_to_string", "std::io::read_to_string"],
    );
    let constant = "mod clock {\n    pub const UNIX_EPOCH: int = 0\n}\n\nuse clock::*\nuse std::time::*\n\nfn main() {\n    println(\"${UNIX_EPOCH}\")\n}\n";
    assert_use_refused(
        constant,
        "main.wj:9",
        &["clock::UNIX_EPOCH", "std::time::UNIX_EPOCH"],
    );
}

/// A return type, a `let` annotation and a type argument (`Holder<Value>`) are uses: `models::*` and `std::json::*` both offer `Value`
/// (must fail with those positions not recorded).
#[test]
fn a_return_type_annotation_and_type_argument_two_globs_offer_are_refused() {
    let models = "mod models {\n    pub struct Value {\n        pub n: int,\n    }\n\n    pub fn make() -> Value {\n        Value { n: 1 }\n    }\n}\n\nuse models::make\nuse models::*\nuse std::json::*\n\n";
    let ret = format!("{models}fn get() -> Value {{\n    make()\n}}\n\nfn main() {{\n    println(\"${{get().n}}\")\n}}\n");
    assert_use_refused(&ret, "main.wj:15", &["models::Value", "std::json::Value"]);
    let annotation = format!("{models}fn main() {{\n    let v: int = make().n\n    let w: Value = make()\n    println(\"${{v + w.n}}\")\n}}\n");
    assert_use_refused(
        &annotation,
        "main.wj:17",
        &["models::Value", "std::json::Value"],
    );
    // a parameterized type, not `Vec<..>` (its own `Type` variant): the argument is the only use
    let argument = "mod boxes {\n    pub struct Holder<T> {\n        pub item: T,\n    }\n}\n\nmod models {\n    pub struct Value {\n        pub n: int,\n    }\n}\n\nuse boxes::Holder\nuse models::*\nuse std::json::*\n\nfn count(h: Holder<Value>) -> int {\n    1\n}\n\nfn main() {\n    println(\"ok\")\n}\n";
    assert_use_refused(
        argument,
        "main.wj:17",
        &["models::Value", "std::json::Value"],
    );
}

/// A variant written in a `let`, `let`-`else` or `for` pattern is a use: `Color::*` and `Shade::*` both offer `Red`
/// (must fail with those patterns not recorded).
#[test]
fn a_variant_two_globs_offer_is_refused_in_let_and_for_patterns() {
    let paint = "mod paint {\n    pub enum Color {\n        Red(int),\n        Blue,\n    }\n\n    pub enum Shade {\n        Red(int),\n        Pale,\n    }\n}\n\nuse paint::Color::*\nuse paint::Shade::*\nuse paint::Color\n\n";
    let let_else = format!("{paint}fn main() {{\n    let c = Color::Blue\n    let Red(n) = c else {{\n        return\n    }}\n    println(\"${{n}}\")\n}}\n");
    assert_use_refused(
        &let_else,
        "main.wj:19",
        &["paint::Color::Red", "paint::Shade::Red"],
    );
    let for_loop = format!("{paint}fn main() {{\n    let cs = vec![(Color::Blue, 1)]\n    for (Red(n), k) in cs {{\n        println(\"${{n + k}}\")\n    }}\n}}\n");
    assert_use_refused(
        &for_loop,
        "main.wj:19",
        &["paint::Color::Red", "paint::Shade::Red"],
    );
}
