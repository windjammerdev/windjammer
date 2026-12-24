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

#[test]
fn a_crate_module_that_does_not_exist_is_not_reported_as_a_std_path() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("main.wj"),
        "use windjammer_runtime::test::*\nuse crate::weather::WeatherSystem\n\nfn main() {\n    let w = WeatherSystem::new()\n}\n",
    )
    .unwrap();
    let (ok, out) = run(dir.path(), &["check"], "main.wj");
    assert!(!ok, "{out}");
    assert!(out.contains("unresolved import `crate::weather::WeatherSystem`") && out.contains("declares no module or item `weather`"), "{out}");
    assert!(!out.contains("std::test"), "the std glob is not the cause:\n{out}");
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
    let (ok, out) = run(dir.path(), &["run", "--interpret", "--no-lint"], "main.wj");
    assert!(ok && out.contains('3'), "{out}");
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
