#![cfg(any(
    not(any(
        feature = "parser_tests",
        feature = "analyzer_tests",
        feature = "codegen_tests",
        feature = "interpreter_tests",
        feature = "conformance_tests",
        feature = "integration_tests",
    )),
    feature = "codegen_tests",
))]

#[path = "common/scratch.rs"]
mod scratch;
/// TDD Test: User-defined functions must shadow built-in runtime mappings
///
/// Bug: The codegen has hardcoded lists of function names (test_macros, test_functions)
/// that get unconditionally redirected to macros or windjammer_runtime::test::* paths.
/// If a user defines their own function with one of these names (e.g., `assert_approx_eq`),
/// the codegen ignores the user's definition and redirects the call anyway.
///
/// Discovered via dogfooding: sdf_test.wj defines a local `assert_approx_eq` helper,
/// but the generated Rust calls `windjammer_runtime::test::assert_approx_eq(...)` instead
/// of the local function, causing an unresolved module error.
///
/// Root Cause: The special-case name checks happen BEFORE consulting the
/// signature_registry, which contains user-defined function information.
///
/// Fix: Check if a function is user-defined (in signature_registry, not extern)
/// before applying any special-case redirects.
#[path = "common/test_utils.rs"]
mod test_utils;
use scratch::Scratch;
use std::process::Command;
use windjammer::intrinsics::Intrinsic;

#[test]
fn test_user_defined_assert_approx_not_redirected() {
    // User defines their own assert_approx_eq — it should NOT be redirected
    // to windjammer_runtime::test::assert_approx_eq
    let code = test_utils::compile_single(
        r#"
fn assert_approx_eq(name: string, actual: f32, expected: f32, epsilon: f32) {
    if (actual - expected).abs() < epsilon {
        println("PASS: {}", name)
    } else {
        println("FAIL: {}", name)
    }
}

fn main() {
    assert_approx_eq("test1", 1.0, 1.0, 0.001)
    assert_approx_eq("test2", 2.5, 2.5, 0.001)
}
"#,
    );

    // The generated Rust should call assert_approx_eq() directly, NOT windjammer_runtime::test::assert_approx_eq()
    assert!(
        !code.contains("windjammer_runtime::test::assert_approx_eq"),
        "User-defined assert_approx_eq was redirected to windjammer_runtime! Generated:\n{}",
        code
    );

    // The function definition should exist
    assert!(
        code.contains("fn assert_approx_eq("),
        "User-defined assert_approx_eq function definition missing. Generated:\n{}",
        code
    );

    // Calls should be plain assert_approx_eq(...) (owned name may be String::from / .to_string()).
    assert!(
        code.contains("assert_approx_eq(\"test1\"")
            || code.contains("assert_approx_eq(\"test1\".to_string()")
            || code.contains("assert_approx_eq(String::from(\"test1\")")
            || code.contains("assert_approx_eq(&\"test1\""),
        "Call to assert_approx_eq should be direct, not qualified. Generated:\n{}",
        code
    );
}

#[test]
fn test_user_defined_assert_gt_not_redirected() {
    // Same bug applies to all test_functions: assert_gt, assert_lt, etc.
    let code = test_utils::compile_single(
        r#"
fn assert_gt(a: f32, b: f32) {
    if a > b {
        println("OK")
    } else {
        println("FAIL")
    }
}

fn main() {
    assert_gt(5.0, 3.0)
}
"#,
    );

    assert!(
        !code.contains("windjammer_runtime::test::assert_gt"),
        "User-defined assert_gt was redirected to windjammer_runtime! Generated:\n{}",
        code
    );

    assert!(
        code.contains("fn assert_gt("),
        "User-defined assert_gt function definition missing. Generated:\n{}",
        code
    );
}

#[test]
fn test_builtin_assert_approx_still_redirected_when_not_user_defined() {
    // When there's NO user-defined assert_approx_eq, it should still redirect
    // to windjammer_runtime::test::assert_approx_eq (existing behavior)
    let code = test_utils::compile_single(
        r#"
fn main() {
    assert_approx_eq(1.0, 1.0, 0.001)
}
"#,
    );

    assert!(
        code.contains("windjammer_runtime::test::assert_approx_eq"),
        "Built-in assert_approx_eq should redirect to windjammer_runtime when not user-defined. Generated:\n{}",
        code
    );
}

/// The file `main.wj` of `files`, compiled and run, and interpreted: what each engine printed, or why it did not.
fn both_engines(files: &[(&str, String)]) -> [String; 2] {
    let wj = env!("CARGO_BIN_EXE_wj");
    let text = |b: &[u8]| String::from_utf8_lossy(b).replace("\r\n", "\n");
    let dir = Scratch::new("own-fn-named-like-a-built-in");
    for (file, src) in files {
        std::fs::write(dir.join(file), src).unwrap();
    }
    let run = |program: &std::path::Path, args: &[&str]| {
        let out = Command::new(program)
            .args(args)
            .current_dir(dir.path())
            .output()
            .unwrap();
        match out.status.success() {
            true => Ok(text(&out.stdout)),
            false => Err(format!(
                "failed: {}{}",
                text(&out.stdout),
                text(&out.stderr)
            )),
        }
    };
    let bin = dir.join(format!("program{}", std::env::consts::EXE_SUFFIX));
    let out_arg = bin.to_string_lossy().to_string();
    let rustc = ["--edition", "2021", "-A", "warnings", "-o", &out_arg];
    let compiled = run(
        wj.as_ref(),
        &["build", "--no-cargo", "--no-lint", "-o", "out", "main.wj"],
    )
    .and_then(|_| run("rustc".as_ref(), &[&rustc[..], &["out/main.rs"]].concat()))
    .and_then(|_| run(&bin, &[]));
    let interpreted = run(wj.as_ref(), &["run", "--interpret", "--no-lint", "main.wj"]);
    [compiled, interpreted].map(|r| r.unwrap_or_else(|e| e))
}

/// Every entry of the built-in registry, in both engines: a program's own function of that name is the one its calls
/// run, declared in the same file, imported by name or by `*`. It has its own result and its own parameters.
#[test]
fn an_own_function_named_like_any_built_in_is_the_one_called() {
    let wrong: Vec<String> = std::thread::scope(|s| {
        let checks: Vec<_> = Intrinsic::ALL
            .iter()
            .map(|i| s.spawn(|| own_function_is_called(i.call_name())))
            .collect();
        checks.into_iter().flat_map(|c| c.join().unwrap()).collect()
    });
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// What a program shows, its files and what it prints.
type Case = (String, Vec<(&'static str, String)>, &'static str);

/// The programs in which the calls of an own `name` do not run it, with what they printed.
fn own_function_is_called(name: &str) -> Vec<String> {
    // `println` cannot report about itself
    let show = |value: &str| match Intrinsic::from_call_name(name) {
        Some(Intrinsic::Println) => format!("    print(\"{value}\\n\")\n"),
        _ => format!("    println(\"{value}\")\n"),
    };
    let one_file = [
        (
            "a number from a number",
            format!("fn {name}(n: int) -> int {{ n * 10 + 7 }}\n"),
            format!("    let a = {name}(4)\n    let v = [{name}(1), {name}(2)]\n")
                + &show(&format!("${{a}} ${{{name}(5)}} ${{v[1]}}")),
            "47 57 27\n",
        ),
        (
            "text from three parameters",
            format!(
                "fn {name}(a: i32, b: i64, c: string) -> string {{ \"${{a}}/${{b}}/${{c}}\" }}\n"
            ),
            format!("    let s = {name}(2, 5000000000, \"q\")\n") + &show("${s}"),
            "2/5000000000/q\n",
        ),
        (
            "no result",
            format!("fn {name}(s: string) {{\n{}}}\n", show("own ${s}")),
            format!("    let w = \"there\"\n    {name}(w)\n    {name}(\"n ${{1 + 2}}\")\n")
                + &show("${w}"),
            "own there\nown n 3\nthere\n",
        ),
        (
            "a false condition",
            format!("fn {name}(ok: bool) -> bool {{ !ok }}\n"),
            format!("    {name}(false)\n    let r = {name}(false)\n") + &show("${r}"),
            "true\n",
        ),
    ];
    let mut programs: Vec<Case> = one_file
        .into_iter()
        .map(|(what, own, body, expected)| {
            let main = format!("{own}fn main() {{\n{body}}}\n");
            (what.to_string(), vec![("main.wj", main)], expected)
        })
        .collect();
    for path in [format!("crate::own::{name}"), "crate::own::*".to_string()] {
        let body = format!("    let a = {name}(4)\n") + &show("${a}");
        let main = format!("mod own\nuse {path}\nfn main() {{\n{body}}}\n");
        let own = format!("pub fn {name}(n: int) -> int {{ n * 10 + 7 }}\n");
        programs.push((
            format!("use {path}"),
            vec![("main.wj", main), ("own.wj", own)],
            "47\n",
        ));
    }
    programs
        .into_iter()
        .flat_map(|(what, files, expected)| {
            let printed = both_engines(&files);
            let label = format!("own `{name}`, {what}");
            ["compiled", "interpreted"]
                .into_iter()
                .zip(printed)
                .filter(move |(_, out)| out != expected)
                .map(move |(engine, out)| format!("{label}, {engine}: {out}"))
        })
        .collect()
}

/// The macro spellings the parser keeps as macro nodes: a print of a value, a list, text, and a macro of Rust's own whose
/// braces hold declarations.
#[test]
fn a_macro_node_is_the_built_in_its_name_is_registered_as() {
    let code = test_utils::compile_single(
        r#"
thread_local! {
    static DEPTH: int = 0
}

fn main() {
    let word = "w"
    println!(word)
    eprint!(word)
    let list = vec!["a", "b"]
    let first = list[0]
    let zeros = vec![0; 3]
    let text = "${word}-${first}"
    println!("${text} ${zeros.len()}")
    let same = "${word}"
    let size = length("${text}")
    let halves = vec![0.5, 1.5]
    let half = halves[1]
    println("${same} ${size} ${half}")
}

fn length(s: string) -> int { s.len() as int }
"#,
    );
    for expected in [
        "thread_local! {\n",
        "static DEPTH",
        "println!(\"{}\", word)",
        "eprint!(\"{}\", word)",
        "vec![\"a\".to_string(), \"b\".to_string()]",
        "vec![0_i64; 3_usize]",
        // text of one text is a copy of it, and text is known to be text where it is used
        "let same = word.to_string();",
        "length(&text)",
        // a list has the type of its elements: a number is read, not cloned
        "let half = halves[1];",
    ] {
        assert!(code.contains(expected), "no `{expected}` in\n{code}");
    }
    assert!(!code.contains("thread_local! {{"), "{code}");
}

/// The generated Rust imports std's `HashMap` and `HashSet` for a program that names them, and not for one that declares
/// them (SPEC-INTR-009; the engines are compared in `always_available_names_test.rs`).
#[test]
fn an_own_type_named_like_a_std_collection_gets_no_std_import() {
    for name in ["HashMap", "HashSet"] {
        let import = format!("use std::collections::{name};");
        let body = "fn main() {\n    let made = make()\n    println(\"${made.n}\")\n}\n";
        let own = format!(
            "struct {name} {{ n: int }}\nfn make() -> {name} {{ {name} {{ n: 1 }} }}\n{body}"
        );
        let code = test_utils::compile_single(&own);
        assert!(!code.contains(&import), "{code}");
        let std = match name {
            "HashMap" => {
                "fn count(m: HashMap<string, int>) -> int { m.len() as int }\nfn main() {}\n"
            }
            _ => "fn count(s: HashSet<int>) -> int { s.len() as int }\nfn main() {}\n",
        };
        let code = test_utils::compile_single(std);
        assert!(code.contains(&import), "{code}");
    }
}
