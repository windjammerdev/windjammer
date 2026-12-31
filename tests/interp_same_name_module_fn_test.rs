#![cfg(any(
    not(any(
        feature = "parser_tests",
        feature = "analyzer_tests",
        feature = "codegen_tests",
        feature = "interpreter_tests",
        feature = "conformance_tests",
        feature = "integration_tests",
    )),
    feature = "interpreter_tests",
))]

//! A function named like its module (`pub fn seq()` in `seq.wj`), imported with `use seq::seq` both by the entry
//! file and by a sibling module that calls it. The sibling's call is the module's function, not an outside crate
//! path re-qualified on every hop (`seq::seq::seq::seq is not implemented by the interpreter`).

use std::fs;
use std::path::Path;
use std::process::{Command, Output};
use tempfile::TempDir;

const WJ: &str = env!("CARGO_BIN_EXE_wj");

fn write(dir: &Path, name: &str, content: &str) {
    let p = dir.join(name);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, content).unwrap();
}

fn run(d: &Path, args: &[&str]) -> (Output, String) {
    let o = Command::new(WJ).args(args).current_dir(d).output().unwrap();
    let s = format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    );
    (o, s)
}

/// `module` holds `pub fn func() -> Result<int, string>`; `render` calls it directly and through `?`.
fn project(d: &Path, entry: &str, module: &str, func: &str, entry_imports_fn: bool) {
    let import = if entry_imports_fn {
        format!("use {module}::{func}\n")
    } else {
        String::new()
    };
    write(
        d,
        entry,
        &format!(
            "{import}use render::direct\nuse render::tried\n\nfn main() {{\n    println(\"direct ${{direct()}}\")\n    match tried() {{\n        Ok(v) => println(\"tried ${{v}}\"),\n        Err(e) => println(\"err ${{e}}\"),\n    }}\n}}\n"
        ),
    );
    write(
        d,
        "render.wj",
        &format!(
            "use {module}::{func}\n\npub fn direct() -> int {{\n    match {func}() {{\n        Ok(v) => v,\n        Err(_) => -1,\n    }}\n}}\n\npub fn tried() -> Result<int, string> {{\n    let v = {func}()?\n    Ok(v + 1)\n}}\n"
        ),
    );
    write(
        d,
        &format!("{module}.wj"),
        &format!("pub fn {func}() -> Result<int, string> {{\n    Ok(41)\n}}\n"),
    );
}

fn run_ok(entry: &str, module: &str, func: &str, entry_imports_fn: bool) {
    let d = TempDir::new().unwrap();
    project(d.path(), entry, module, func, entry_imports_fn);
    let (o, s) = run(d.path(), &["run", "--interpret", entry]);
    assert!(o.status.success(), "{s}");
    assert!(s.contains("direct 41"), "{s}");
    assert!(s.contains("tried 42"), "{s}");
}

#[test]
fn same_name_fn_called_from_sibling_when_script_entry_imports_it_too() {
    run_ok("entry.wj", "seq", "seq", true);
}

#[test]
fn same_name_fn_called_from_sibling_when_main_entry_imports_it_too() {
    run_ok("main.wj", "seq", "seq", true);
}

#[test]
fn same_name_fn_called_from_sibling_when_only_the_sibling_imports_it() {
    run_ok("entry.wj", "seq", "seq", false);
}

#[test]
fn control_different_names_called_from_sibling() {
    run_ok("entry.wj", "seq", "build", true);
    run_ok("main.wj", "seq", "build", true);
}

#[test]
fn same_name_fn_called_from_sibling_in_interpreted_test() {
    let d = TempDir::new().unwrap();
    project(d.path(), "entry.wj", "seq", "seq", true);
    write(
        d.path(),
        "render_verify.wj",
        "use seq::seq\nuse render::direct\nuse render::tried\n\nfn test_calls() {\n    assert_eq(direct(), 41)\n    assert_eq(tried(), Ok(42))\n}\n",
    );
    let (o, s) = run(d.path(), &["test", "--interpret", "render_verify.wj"]);
    assert!(o.status.success(), "{s}");
    assert!(s.contains("1 passed; 0 failed"), "{s}");
}
