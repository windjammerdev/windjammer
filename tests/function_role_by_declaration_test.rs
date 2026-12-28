//! A function's role is read from its declaration. A program starts at `fn main` of its entry file (SPEC-ITEM-007), and
//! a `test_*` function of a `*_test.wj` file is a test (SPEC-ATTR-003). A function that only shares the name, in a type,
//! an inline module or a library file, is an ordinary function in both engines.

use std::process::{Command, Stdio};
use windjammer::analyzer::Analyzer;
use windjammer::codegen::rust::CodeGenerator;
use windjammer::lexer::Lexer;
use windjammer::parser::Parser;
use windjammer::CompilationTarget;

const WJ: &str = env!("CARGO_BIN_EXE_wj");

enum Build {
    Entry,
    Library,
}

/// The Rust of one file, built as a program's entry file or as a module of a library.
fn emitted(source: &str, file: &str, build: Build) -> String {
    let tokens = Lexer::new(source).tokenize_with_locations();
    let program = Parser::new(tokens).parse().expect("parses");
    let (functions, signatures, _) = Analyzer::new().analyze_program(&program).expect("analyzes");
    let mut generator = match build {
        Build::Entry => CodeGenerator::new(signatures, CompilationTarget::Rust),
        Build::Library => CodeGenerator::new_for_module(signatures, CompilationTarget::Rust),
    };
    generator.set_source_file(file);
    generator.generate_program(&program, &functions)
}

/// The attribute lines and the signature line of every function whose signature contains `signature`.
fn attributes_of(rust: &str, signature: &str) -> Vec<String> {
    let lines: Vec<&str> = rust
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    let at = lines
        .iter()
        .position(|l| l.contains(signature))
        .unwrap_or_else(|| panic!("no `{signature}` in:\n{rust}"));
    let mut found: Vec<String> = lines[..at]
        .iter()
        .rev()
        .take_while(|l| l.starts_with("#["))
        .map(|l| l.to_string())
        .collect();
    found.reverse();
    found
}

/// Runs `wj` on the files and returns its output, failing on a non-zero exit.
fn wj(files: &[(&str, &str)], args: &[&str]) -> String {
    let tmp = tempfile::tempdir().unwrap();
    for (name, text) in files {
        let path = tmp.path().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    let out = Command::new(WJ)
        .args(args)
        .current_dir(tmp.path())
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(
        out.status.success(),
        "wj {args:?}: {:?}\n{stdout}{}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr)
    );
    stdout
}

const ASYNC_MAINS: &str = r#"
mod job {
    pub async fn main() -> int { 4 }
}

struct Task { id: int }

impl Task {
    pub async fn main(self) -> int { self.id }
}

async fn main() {
    let task = Task { id: 5 }
    println("${job::main().await} ${task.main().await}")
}
"#;

#[test]
fn only_the_entry_starts_the_async_runtime() {
    let rust = emitted(ASYNC_MAINS, "main.wj", Build::Entry);
    assert_eq!(
        attributes_of(&rust, "async fn main() {"),
        ["#[tokio::main]"],
        "{rust}"
    );
    assert_eq!(
        rust.matches("#[tokio::main]").count(),
        1,
        "a module's or a type's `main` is awaited, not started:\n{rust}"
    );
}

#[test]
fn a_wrapped_method_called_main_does_not_start_the_runtime() {
    let source = "struct Task { id: int }\n\nimpl Task {\n    @requires(self.id > 0)\n    pub async fn main(self) -> int { self.id }\n}\n\n@requires(1 > 0)\nasync fn main() {\n    println(\"start\")\n}\n";
    let rust = emitted(source, "main.wj", Build::Entry);
    assert_eq!(rust.matches("#[tokio::main]").count(), 1, "{rust}");
}

#[test]
fn a_library_keeps_a_main_it_exports_or_calls() {
    let exported = emitted("pub fn main() -> int { 3 }\n", "job.wj", Build::Library);
    assert!(
        exported.contains("pub fn main() -> i64"),
        "an exported `main` is part of the library:\n{exported}"
    );
    let called = emitted(
        "fn main() -> int { 3 }\npub fn twice() -> int { main() * 2 }\n",
        "job.wj",
        Build::Library,
    );
    assert!(
        called.contains("fn main() -> i64"),
        "`twice` calls it:\n{called}"
    );
    let in_a_library = emitted(
        "pub async fn main() -> int { 3 }\n",
        "job.wj",
        Build::Library,
    );
    assert!(
        !in_a_library.contains("tokio"),
        "no program starts in a library file:\n{in_a_library}"
    );
}

/// What stays: a library file's private `fn main` that nothing calls only tries the file out.
#[test]
fn a_library_leaves_out_a_main_nothing_can_use() {
    let rust = emitted(
        "pub fn area(w: int) -> int { w * w }\nfn main() {\n    println(\"${area(2)}\")\n}\n",
        "area.wj",
        Build::Library,
    );
    assert!(
        rust.contains("fn area") && !rust.contains("fn main"),
        "{rust}"
    );
}

const JOB: &str = "pub fn main() -> int { 3 }\npub fn twice() -> int { main() * 2 }\n";

#[test]
fn a_modules_main_runs_the_same_in_both_engines() {
    let main = "use crate::shapes::area\nuse crate::shapes::job\n\nfn main() {\n    println(\"${job::main()} ${job::twice()} ${area::twice()}\")\n}\n";
    // one module exports its `main`, the other calls its own private one
    let private = JOB.replacen("pub ", "", 1);
    let files = [
        ("wj.toml", "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n"),
        ("src/main.wj", main),
        ("src/shapes/mod.wj", "pub mod area\npub mod job\n"),
        ("src/shapes/job.wj", JOB),
        ("src/shapes/area.wj", private.as_str()),
    ];
    for engine in ["--interpret", "--compiled"] {
        let out = wj(&files, &["run", engine, "--no-lint", "src/main.wj"]);
        assert!(out.ends_with("3 6 6\n"), "{engine}: {out}");
    }
}

/// `--library` drops the `fn main` that tries a library out, not one that is part of it.
#[test]
fn a_library_build_keeps_an_exported_main() {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(tmp.path().join("src")).unwrap();
    std::fs::write(
        tmp.path().join("wj.toml"),
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    std::fs::write(tmp.path().join("src/lib.wj"), JOB).unwrap();
    let out = Command::new(WJ)
        .args(["build", "src", "--output", "out", "--library", "--no-cargo"])
        .current_dir(tmp.path())
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let rust = std::fs::read_to_string(tmp.path().join("out/lib.rs")).unwrap();
    assert!(
        rust.contains("pub fn main() -> i64") && rust.contains("fn twice"),
        "{rust}"
    );
}

const SUITE: &str = r#"
struct Suite { n: int }

impl Suite {
    fn test_in_type() { assert_eq(1 + 1, 2) }
    fn test_total(self) -> int { self.n }
}

fn test_free() {
    let suite = Suite { n: 2 }
    assert_eq(suite.test_total(), 2)
}
"#;

#[test]
fn a_types_function_never_gets_the_test_attribute() {
    let rust = emitted(SUITE, "suite_test.wj", Build::Library);
    assert_eq!(
        rust.matches("#[test]").count(),
        1,
        "Rust refuses `#[test]` in an impl:\n{rust}"
    );
    assert!(
        attributes_of(&rust, "fn test_free()").contains(&"#[test]".to_string()),
        "{rust}"
    );
}

#[test]
fn a_types_tests_run_in_both_engines() {
    let interpreted = wj(
        &[("suite_test.wj", SUITE)],
        &["test", "--interpret", "suite_test.wj"],
    );
    assert!(interpreted.contains("2 passed; 0 failed"), "{interpreted}");
    let compiled = wj(&[("suite_test.wj", SUITE)], &["test", "suite_test.wj"]);
    assert!(compiled.contains("2 passed"), "{compiled}");
}

/// The file and the decorator decide, not the name alone.
#[test]
fn a_function_named_test_is_a_test_only_by_the_rule_of_its_file() {
    let named = "fn test_sum() -> int { 2 }\n";
    assert!(!emitted(named, "sums.wj", Build::Library).contains("#[test]"));
    assert!(emitted(named, "sums_test.wj", Build::Library).contains("#[test]"));
    // a folder that carries the name of a test file is no test file
    assert!(!emitted(named, "old_test.wj/sums.wj", Build::Library).contains("#[test]"));
    let decorated = emitted(
        "@test\nfn sums() { assert_eq(1, 1) }\n",
        "sums.wj",
        Build::Library,
    );
    assert_eq!(decorated.matches("#[test]").count(), 1, "{decorated}");
}

#[test]
fn a_named_test_with_a_wrapping_decorator_is_a_test_once() {
    let rust = emitted(
        "@timeout(1000)\nfn test_slow() { assert_eq(1, 1) }\n",
        "slow_test.wj",
        Build::Library,
    );
    assert_eq!(rust.matches("#[test]").count(), 1, "{rust}");
}

/// The modules a build compiles only for tests are the ones a directory module does not re-export.
#[test]
fn a_directory_module_re_exports_no_test_module() {
    let source = "pub mod area\npub mod area_test\npub mod test_area\n";
    let tokens = Lexer::new(source).tokenize_with_locations();
    let program = Parser::new(tokens).parse().unwrap();
    let (functions, signatures, _) = Analyzer::new().analyze_program(&program).unwrap();
    let mut generator = CodeGenerator::new_for_module(signatures, CompilationTarget::Rust);
    generator.set_source_file("shapes/mod.wj");
    generator.set_output_file("out/shapes/mod.rs");
    let rust = generator.generate_program(&program, &functions);
    let exported: Vec<&str> = rust.lines().filter(|l| l.starts_with("pub use")).collect();
    assert_eq!(
        exported,
        ["pub use self::area::*;"],
        "`area_test` is declared under `#[cfg(test)]`:\n{rust}"
    );
}

/// `wj test --interpret` of one file, whatever its verdict.
fn verdict(source: &str) -> String {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(tmp.path().join("sums.wj"), source).unwrap();
    let out = Command::new(WJ)
        .args(["test", "--interpret", "--allow-empty", "sums.wj"])
        .current_dir(tmp.path())
        .stdin(Stdio::null())
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).to_string()
}

/// A changed declaration changes what runs: the same body is a property test, a table of cases, one test or none.
#[test]
fn the_interpreter_runs_a_test_as_its_decorator_says() {
    let run = |decorator: &str| {
        verdict(&format!(
            "{decorator}\nfn checks(a: int, b: int) {{ assert(a + b != 7) }}\n"
        ))
    };
    assert!(run("@property_test(3, seed = 7)").contains("checks ... ok (3 cases)"));
    assert!(run("@test_cases([(1, 2), (2, 2)])").contains("checks ... ok\n"));
    assert!(
        run("@test_cases([(1, 2), (3, 4)])").contains("checks ... FAILED"),
        "the second case fails"
    );
    assert!(!run("@inline").contains("checks"), "no test");
}

/// The seed is the argument called `seed`: the same one draws the same cases.
#[test]
fn a_property_tests_seed_is_read_by_its_name() {
    let run = |seed: u32| {
        verdict(&format!(
            "@property_test(4, seed = {seed})\nfn checks(n: int) {{ assert(n == 0 && n == 1) }}\n"
        ))
    };
    let drawn = |text: String| {
        text.lines()
            .find(|l| l.contains("inputs"))
            .unwrap_or_else(|| panic!("{text}"))
            .to_string()
    };
    let first = drawn(run(7));
    assert_eq!(first, drawn(run(7)));
    assert_ne!(
        first.replace("seed 7", ""),
        drawn(run(8)).replace("seed 8", "")
    );
}

/// The interpreter compiles a hot function without a result as one unit, but not the function the run starts at, which
/// is called once. A method and a module's function called `main` are called often here.
#[test]
fn a_hot_function_called_main_is_compiled_like_any_other() {
    let program = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/engine_parity/jit_fnunit_own_main.wj"
    );
    let out = Command::new(WJ)
        .args(["run", "--interpret", "--no-lint", program])
        .env("WJ_JIT_DEBUG", "1")
        .env("WJ_JIT_LOOP_HOT", "0")
        .env_remove("WJ_JIT")
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "[0, 600, 1200, 1800] [0, 300, 600, 900]\n"
    );
    let counts = String::from_utf8_lossy(&out.stderr).to_string();
    let units = counts
        .split("fnunit ")
        .nth(1)
        .and_then(|rest| rest.split_whitespace().next())
        .unwrap_or("0");
    assert_ne!(units, "0", "no function ran as a unit:\n{counts}");
}
