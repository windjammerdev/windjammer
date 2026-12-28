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
    feature = "integration_tests",
))]

//! A path written from `crate::` names the program's own modules. With `use windjammer_runtime::test::*` in scope the
//! checker used to resolve `crate::weather::WeatherSystem` through that glob and report `std::test declares no weather`
//! (and `std::math::Vec2` for `crate::math::Vec2`), so a test file whose library modules were not found read as a std
//! mistake. The glob never brings in a module of the program: the refusal names the missing crate module, and a module
//! the crate does declare resolves through the crate, with or without the glob.

use std::fs;
use std::path::Path;
use std::process::Command;

const WJ: &str = env!("CARGO_BIN_EXE_wj");

fn run(dir: &Path, args: &[&str], file: &str) -> (bool, String) {
    let o = Command::new(WJ).args(args).arg(dir.join(file)).env("NO_COLOR", "1").output().unwrap();
    (o.status.success(), format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)))
}

const MISSING_WITH_GLOB: &str =
    "use windjammer_runtime::test::*\nuse crate::weather::WeatherSystem\n\nfn main() {\n    let w = WeatherSystem::new()\n}\n";
const MISSING_WITHOUT_GLOB: &str = "use crate::weather::WeatherSystem\n\nfn main() {\n    let w = WeatherSystem::new()\n}\n";

/// One WJ0006 diagnostic: its header (`error[WJ0006]: ..`) is counted, not the code's other mentions in its footer
/// (`= explain: wj explain WJ0006`).
fn assert_one_crate_module_refusal(out: &str, name: &str) {
    assert_eq!(
        out.matches("[WJ0006]").count(),
        1,
        "exactly one WJ0006:\n{out}"
    );
    assert!(out.contains(name), "{out}");
    assert!(!out.contains("std::test") && !out.contains("std::math"), "the std glob is not the cause:\n{out}");
}

fn missing_module_output(args: &[&str], source: &str) -> (bool, String) {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("main.wj"), source).unwrap();
    run(dir.path(), args, "main.wj")
}

#[test]
fn a_crate_module_that_does_not_exist_is_one_refusal_with_or_without_a_std_glob_in_check() {
    for source in [MISSING_WITH_GLOB, MISSING_WITHOUT_GLOB] {
        let (ok, out) = missing_module_output(&["check"], source);
        assert!(!ok, "{out}");
        assert_one_crate_module_refusal(&out, "weather");
    }
}

#[test]
fn a_crate_module_that_does_not_exist_is_one_refusal_with_or_without_a_std_glob_when_interpreted() {
    for source in [MISSING_WITH_GLOB, MISSING_WITHOUT_GLOB] {
        let (ok, out) = missing_module_output(&["run", "--interpret", "--no-lint"], source);
        assert!(!ok, "{out}");
        assert_one_crate_module_refusal(&out, "weather");
    }
}

#[test]
fn a_crate_module_that_does_not_exist_is_one_refusal_with_or_without_a_std_glob_when_compiled() {
    for source in [MISSING_WITH_GLOB, MISSING_WITHOUT_GLOB] {
        let (ok, out) = missing_module_output(&["run", "--compiled", "--no-lint"], source);
        assert!(!ok, "{out}");
        assert_one_crate_module_refusal(&out, "weather");
    }
}

#[test]
fn a_missing_crate_item_imported_as_the_last_segment_is_one_refusal_with_a_std_glob() {
    let source = "use windjammer_runtime::test::*\nuse crate::weather\n\nfn main() {\n    println(\"x\")\n}\n";
    let (ok, out) = missing_module_output(&["check"], source);
    assert!(!ok, "{out}");
    assert_one_crate_module_refusal(&out, "weather");
}

#[test]
fn a_name_the_std_glob_declares_may_be_written_from_crate() {
    let source = "use windjammer_runtime::test::*\nuse crate::assert_eq\n\nfn main() {\n    assert_eq(1, 1)\n}\n";
    let (ok, out) = missing_module_output(&["check"], source);
    assert!(ok && !out.contains("WJ0006"), "{out}");
}

#[test]
fn a_missing_crate_module_is_not_reported_as_a_std_module_for_any_std_glob() {
    let source = "use windjammer_runtime::math::*\nuse crate::math::Vec2\n\nfn main() {\n    let v = Vec2::new(1.0, 2.0)\n}\n";
    let (ok, out) = missing_module_output(&["check"], source);
    assert!(!ok, "{out}");
    assert_one_crate_module_refusal(&out, "math");
}

#[test]
fn a_crate_module_the_package_declares_resolves_through_the_crate_with_the_glob_in_scope() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("weather.wj"), "pub struct WeatherSystem {\n    pub t: int,\n}\n\nimpl WeatherSystem {\n    pub fn new() -> WeatherSystem {\n        WeatherSystem { t: 3 }\n    }\n}\n").unwrap();
    fs::write(
        dir.path().join("main.wj"),
        "use windjammer_runtime::test::*\nuse crate::weather::WeatherSystem\n\nfn main() {\n    let w = WeatherSystem::new()\n    println(\"{}\", w.t)\n}\n",
    )
    .unwrap();
    for engine in ["--interpret", "--compiled"] {
        let (ok, out) = run(dir.path(), &["run", engine, "--no-lint"], "main.wj");
        assert!(ok && out.contains('3'), "{engine}:\n{out}");
    }
}

#[test]
fn a_name_the_std_module_does_declare_still_resolves_through_the_glob() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("main.wj"),
        "use windjammer_runtime::test::*\n\nfn main() {\n    assert_eq(1, 1)\n    println(\"ok\")\n}\n",
    )
    .unwrap();
    let (ok, out) = run(dir.path(), &["run", "--interpret", "--no-lint"], "main.wj");
    assert!(ok && out.contains("ok"), "{out}");
}
