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

//! A dependency cycle among Windjammer packages is an error whose chain names each package by the
//! key it was declared under (the root by its `[package]` name), as `wj.lock`'s cycle error does,
//! and whose trailing path is the canonical directory of the package depended on again.

#[path = "common/toml_path.rs"]
mod toml_path;

use std::fs;
use std::path::Path;
use toml_path::toml_path;

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, text).unwrap();
}

/// A package `name` in the directory `dir` whose `wj.toml` declares `deps`, `(key, path)`.
fn package(root: &Path, dir: &str, name: &str, deps: &[(&str, &str)]) {
    let deps: String = deps
        .iter()
        .map(|(k, p)| format!("{k} = {{ path = {} }}\n", toml_path(Path::new(p))))
        .collect();
    write(
        root,
        &format!("{dir}/wj.toml"),
        &format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\n\n[dependencies]\n{deps}"),
    );
    write(
        root,
        &format!("{dir}/src/mod.wj"),
        "pub fn f() -> int { 1 }\n",
    );
}

fn cycle_error(root: &Path) -> String {
    windjammer::package::graph::build_order(root).unwrap_err()
}

#[test]
fn a_three_package_cycle_names_every_package_in_order() {
    let tmp = tempfile::tempdir().unwrap();
    let r = tmp.path();
    package(r, "a", "a", &[("b", "../b")]);
    package(r, "b", "b", &[("c", "../c")]);
    package(r, "c", "c", &[("a", "../a")]);
    let found = cycle_error(&r.join("a"));
    assert!(
        found.starts_with("dependency cycle through `a`: `a` -> `b` -> `c` -> `a`"),
        "{found}"
    );
    let a = fs::canonicalize(r.join("a")).unwrap();
    assert!(found.contains(&a.display().to_string()), "{found}");
}

#[test]
fn a_package_that_depends_on_itself_is_a_cycle_of_one() {
    let tmp = tempfile::tempdir().unwrap();
    let r = tmp.path();
    package(r, "a", "a", &[("a", ".")]);
    let found = cycle_error(&r.join("a"));
    assert!(
        found.starts_with("dependency cycle through `a`: `a` -> `a`"),
        "{found}"
    );
}

#[test]
fn packages_in_folders_sharing_a_name_are_told_apart_by_their_keys() {
    let tmp = tempfile::tempdir().unwrap();
    let r = tmp.path();
    package(r, "app", "app", &[("core_x", "../x/core")]);
    package(r, "x/core", "core_x", &[("core_y", "../../y/core")]);
    package(r, "y/core", "core_y", &[("core_x", "../../x/core")]);
    let found = cycle_error(&r.join("app"));
    assert!(
        found.starts_with("dependency cycle through `core_x`: `core_x` -> `core_y` -> `core_x`"),
        "{found}"
    );
}

#[test]
fn the_root_is_named_by_its_package_name_not_its_folder() {
    let tmp = tempfile::tempdir().unwrap();
    let r = tmp.path();
    package(r, "checkout", "app", &[("sib", "../sib")]);
    package(r, "sib", "sib", &[("app", "../checkout")]);
    let found = cycle_error(&r.join("checkout"));
    assert!(
        found.starts_with("dependency cycle through `app`: `app` -> `sib` -> `app`"),
        "{found}"
    );
}

#[test]
fn the_trailing_path_is_canonical_however_the_package_was_declared() {
    let tmp = tempfile::tempdir().unwrap();
    let r = tmp.path();
    package(r, "a", "a", &[("b", "../b")]);
    package(r, "b", "b", &[("a", "../b/../a")]);
    let found = cycle_error(&r.join("a"));
    let a = fs::canonicalize(r.join("a")).unwrap();
    assert!(found.ends_with(&format!("({})", a.display())), "{found}");
    assert!(!found.contains(".."), "{found}");
}

#[test]
fn a_package_is_named_by_the_key_it_was_declared_under_not_its_package_name() {
    let tmp = tempfile::tempdir().unwrap();
    let r = tmp.path();
    package(r, "app", "app", &[("lib_alias", "../lib")]);
    package(r, "lib", "lib", &[("app", "../app")]);
    let found = cycle_error(&r.join("app"));
    assert!(
        found.starts_with("dependency cycle through `app`: `app` -> `lib_alias` -> `app`"),
        "{found}"
    );
}

#[test]
fn a_package_depended_on_again_under_another_key_shows_both_keys() {
    // the chain opens with the name the root goes by and closes with the key it is depended on
    // again under: each package as it was declared there, not one name for both
    let tmp = tempfile::tempdir().unwrap();
    let r = tmp.path();
    package(r, "app", "app", &[("lib_alias", "../lib")]);
    package(r, "lib", "lib", &[("main_app", "../app")]);
    let found = cycle_error(&r.join("app"));
    assert!(
        found
            .starts_with("dependency cycle through `main_app`: `app` -> `lib_alias` -> `main_app`"),
        "{found}"
    );
}

#[test]
fn the_lock_cycle_error_has_the_same_form() {
    // keyed by name, the lock walk does not hold the project itself: its chain starts at the first
    // key declared again
    let tmp = tempfile::tempdir().unwrap();
    let r = tmp.path();
    package(r, "app", "app", &[("lib_alias", "../lib")]);
    package(r, "lib", "lib", &[("app", "../app")]);
    let old = Default::default();
    let policy = windjammer::package::lock::Policy::Follow;
    let found = windjammer::package::lock::plan(&r.join("app"), &old, policy).unwrap_err();
    assert!(
        found.starts_with(
            "dependency cycle through `lib_alias`: `lib_alias` -> `app` -> `lib_alias`"
        ),
        "{found}"
    );
    let lib = fs::canonicalize(r.join("lib")).unwrap();
    assert!(found.ends_with(&format!("({})", lib.display())), "{found}");
}

#[test]
fn a_cycle_through_a_dev_dependency_is_an_error_naming_its_key() {
    let tmp = tempfile::tempdir().unwrap();
    let r = tmp.path();
    package(r, "app", "app", &[]);
    let manifest = r.join("app/wj.toml");
    let text = fs::read_to_string(&manifest).unwrap();
    fs::write(
        &manifest,
        format!("{text}\n[dev-dependencies]\nchecks = {{ path = \"../checker\" }}\n"),
    )
    .unwrap();
    package(r, "checker", "checker", &[("app", "../app")]);
    let found = windjammer::package::graph::package_graph(&r.join("app"), true)
        .err()
        .unwrap();
    assert!(
        found.starts_with("dependency cycle through `app`: `app` -> `checks` -> `app`"),
        "{found}"
    );
    // without the dev-dependencies there is no cycle
    assert!(windjammer::package::graph::package_graph(&r.join("app"), false).is_ok());
}

#[test]
fn the_project_name_is_its_wj_toml_package_name() {
    let tmp = tempfile::tempdir().unwrap();
    let r = tmp.path();
    package(r, "checkout", "app", &[]);
    let name = windjammer::module_system::project::package_name;
    assert_eq!(name(&r.join("checkout")).as_deref(), Some("app"));
    write(r, "empty/wj.toml", "[package]\nname = \"\"\n");
    assert_eq!(name(&r.join("empty")), None);
    assert_eq!(name(&r.join("missing")), None);
}
