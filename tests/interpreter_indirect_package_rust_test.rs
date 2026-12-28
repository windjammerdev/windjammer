//! `wj test --interpret` serves the own Rust half (`ffi/`) of every package the project's dependency graph holds,
//! not only of the packages the project's own `wj.toml` names (docs/design/interp-package-rust-half.md).
//!
//! Every expected number comes from the constant the Rust half returns, and each passing case runs once more with a
//! wrong expectation, which must fail, so a pass is never a test that did not run.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const WJ: &str = env!("CARGO_BIN_EXE_wj");

fn text(o: &Output) -> String {
    format!(
        "status {:?}\n--- stdout\n{}\n--- stderr\n{}",
        o.status.code(),
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

fn write(path: &Path, body: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, body).unwrap();
}

/// Packages side by side in one temporary directory.
struct Packages(tempfile::TempDir);

impl Packages {
    fn new() -> Packages {
        Packages(tempfile::TempDir::new().unwrap())
    }

    fn dir(&self, name: &str) -> PathBuf {
        self.0.path().join(name)
    }

    /// `<dir>/wj.toml` of a package `name` that depends on `deps`, `(name in the manifest, directory)`, and grants `ffi`
    /// to those and to `reached`, the packages it needs only through them.
    fn manifest(&self, dir: &str, name: &str, deps: &[(&str, &str)], reached: &[&str]) {
        let mut t = format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\n\n[capabilities]\nffi = true\n\n[dependencies]\n");
        for (dep, at) in deps {
            t.push_str(&format!("{dep} = {{ path = \"../{at}\" }}\n"));
        }
        for dep in deps.iter().map(|(dep, _)| dep).chain(reached) {
            t.push_str(&format!(
                "\n[capabilities.dependencies.{dep}]\nffi = true\n"
            ));
        }
        write(&self.dir(dir).join("wj.toml"), &t);
    }

    /// A Rust half: `ffi/mod.rs` with `extern "C" fn <symbol>() -> i64`, and `src/<module>.wj` whose `answer()` calls it.
    fn rust_half(&self, dir: &str, module: &str, symbol: &str, value: i64) {
        let d = self.dir(dir);
        write(&d.join("Cargo.toml"), &format!("[package]\nname = \"{module}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[lib]\npath = \"lib.rs\"\n"));
        write(&d.join("lib.rs"), "mod ffi;\n");
        write(
            &d.join("ffi/mod.rs"),
            &format!("#[no_mangle]\npub extern \"C\" fn {symbol}() -> i64 {{\n    {value}\n}}\n"),
        );
        self.wj(
            dir,
            module,
            &format!(
                "extern fn {symbol}() -> i64\n\npub fn answer() -> i64 {{\n    {symbol}()\n}}\n"
            ),
        );
    }

    fn wj(&self, dir: &str, module: &str, body: &str) {
        write(
            &self.dir(dir).join("src").join(format!("{module}.wj")),
            body,
        );
    }

    /// `leaf`, whose `answer()` is 42 and comes from Rust.
    fn leaf(&self) {
        self.manifest("leaf", "leaf", &[], &[]);
        self.rust_half("leaf", "leaf", "leaf_answer", 42);
    }

    /// `mid`, a package without Rust of its own whose `twice()` doubles `leaf`'s answer.
    fn mid(&self) {
        self.manifest("mid", "mid", &[("leaf", "leaf")], &[]);
        self.wj(
            "mid",
            "mid",
            "use leaf::leaf::answer\n\npub fn twice() -> i64 {\n    answer() * 2\n}\n",
        );
    }

    fn test(&self, dir: &str) -> Output {
        Command::new(WJ)
            .args(["test", "--interpret", "src"])
            .current_dir(self.dir(dir))
            .env_remove("WJ_CAPS")
            .env_remove("WJ_AGENT")
            .output()
            .unwrap()
    }

    /// `src/it_test.wj` in `dir`: `imports`, then one test that `expr` is `want`. It passes, and fails for `want + 1`.
    fn passes_only_for(&self, dir: &str, imports: &str, expr: &str, want: i64) {
        let body = |n: i64| {
            format!("{imports}\n@test\nfn test_value() {{\n    assert_eq({expr}, {n})\n}}\n")
        };
        self.wj(dir, "it_test", &body(want));
        let o = self.test(dir);
        assert!(
            o.status.success() && text(&o).contains("1 passed"),
            "{}",
            text(&o)
        );
        self.wj(dir, "it_test", &body(want + 1));
        let o = self.test(dir);
        assert!(
            !o.status.success()
                && text(&o).contains("assert_eq")
                && text(&o).contains(&want.to_string()),
            "the wrong value passed or failed for another reason\n{}",
            text(&o)
        );
    }
}

#[test]
fn a_dependency_of_a_dependency_serves_its_rust_half() {
    let p = Packages::new();
    p.leaf();
    p.mid();
    p.manifest("app", "app", &[("mid", "mid")], &["leaf"]);
    p.passes_only_for("mid", "use crate::mid::twice\n", "twice()", 84);
    p.passes_only_for("app", "use mid::mid::twice\n", "twice()", 84);
}

#[test]
fn a_package_three_dependencies_away_serves_its_rust_half() {
    let p = Packages::new();
    p.leaf();
    p.mid();
    p.manifest("top", "top", &[("mid", "mid")], &["leaf"]);
    p.rust_half("top", "top", "top_answer", 1);
    p.wj("top", "sum", "use mid::mid::twice\nuse crate::top::answer\n\npub fn sum() -> i64 {\n    twice() + answer()\n}\n");
    p.manifest("app", "app", &[("top", "top")], &["mid", "leaf"]);
    p.passes_only_for("app", "use top::sum::sum\n", "sum()", 85);
}

/// Serving an indirect package grants it nothing: its extern needs the project's grant like a direct one's.
#[test]
fn an_indirect_packages_extern_without_a_grant_is_refused() {
    let p = Packages::new();
    p.leaf();
    p.mid();
    p.manifest("app", "app", &[("mid", "mid")], &[]);
    p.wj(
        "app",
        "it_test",
        "use mid::mid::twice\n\n@test\nfn test_value() {\n    assert_eq(twice(), 84)\n}\n",
    );
    let o = p.test("app");
    let out = text(&o);
    assert!(
        !o.status.success()
            && out.contains("capability denied: ffi(leaf_answer) (dependency `leaf`)"),
        "{out}"
    );
}

/// Two dependencies reach `leaf`, and one of them calls it `base`: it is one package with one Rust half.
#[test]
fn a_package_reached_by_two_routes_is_served_once() {
    let p = Packages::new();
    p.leaf();
    for (side, leaf) in [("left", "leaf"), ("right", "base")] {
        p.manifest(side, side, &[(leaf, "leaf")], &[]);
        p.wj(
            side,
            side,
            &format!(
                "use {leaf}::leaf::answer\n\npub fn {side}_answer() -> i64 {{\n    answer()\n}}\n"
            ),
        );
    }
    p.manifest(
        "app",
        "app",
        &[("left", "left"), ("right", "right")],
        &["leaf", "base"],
    );
    p.passes_only_for(
        "app",
        "use left::left::left_answer\nuse right::right::right_answer\n",
        "left_answer() + right_answer()",
        84,
    );
}

#[test]
fn an_indirect_dependency_cycle_is_named() {
    let p = Packages::new();
    p.leaf();
    p.manifest("leaf", "leaf", &[("mid", "mid")], &[]);
    p.mid();
    p.manifest("app", "app", &[("mid", "mid")], &["leaf"]);
    p.wj(
        "app",
        "it_test",
        "use mid::mid::twice\n\n@test\nfn test_value() {\n    assert_eq(twice(), 84)\n}\n",
    );
    let o = p.test("app");
    let out = text(&o);
    assert!(
        !o.status.success() && out.contains("error: dependency cycle through `mid`"),
        "{out}"
    );
    assert!(
        out.contains("the Rust half of the dependencies of")
            && !out.contains("no host bridge provides it"),
        "{out}"
    );
}

#[test]
fn a_missing_indirect_package_is_named_with_the_manifest_that_declares_it() {
    let p = Packages::new();
    p.mid();
    p.manifest("app", "app", &[("mid", "mid")], &["leaf"]);
    p.wj(
        "app",
        "it_test",
        "use mid::mid::twice\n\n@test\nfn test_value() {\n    assert_eq(twice(), 84)\n}\n",
    );
    let o = p.test("app");
    let out = text(&o);
    assert!(
        !o.status.success()
            && out.contains("module `leaf` not resolved")
            && out.contains("dependency chain: app -> mid")
            && out.contains("does not exist"),
        "{out}"
    );
}

/// Two different packages called `util`, each with a Rust half: the refusal says so. It is not a failed cargo build
/// of the generated host.
#[test]
fn two_indirect_packages_of_one_name_are_refused_by_name() {
    let p = Packages::new();
    for (side, util, value) in [("left", "util_a", 1), ("right", "util_b", 2)] {
        p.manifest(util, "util", &[], &[]);
        p.rust_half(util, "util", "util_answer", value);
        p.manifest(side, side, &[("util", util)], &[]);
        p.wj(
            side,
            side,
            &format!(
                "use util::util::answer\n\npub fn {side}_answer() -> i64 {{\n    answer()\n}}\n"
            ),
        );
    }
    p.manifest(
        "app",
        "app",
        &[("left", "left"), ("right", "right")],
        &["util"],
    );
    p.wj("app", "it_test", "use left::left::left_answer\nuse right::right::right_answer\n\n@test\nfn test_value() {\n    assert_eq(left_answer() + right_answer(), 3)\n}\n");
    let o = p.test("app");
    let out = text(&o);
    assert!(
        !o.status.success() && out.contains("dependency `util` names two packages"),
        "{out}"
    );
    assert!(!out.contains("crate host build failed"), "{out}");
}

/// The project has the name of a package it depends on: its own Rust half is served, and a warning names the other.
#[test]
fn a_dependency_named_like_the_project_does_not_break_the_projects_own_rust_half() {
    let p = Packages::new();
    p.leaf();
    p.manifest("app", "leaf", &[("leaf", "leaf")], &[]);
    p.rust_half("app", "own", "own_answer", 5);
    p.passes_only_for("app", "use crate::own::answer\n", "answer()", 5);
    let out = text(&p.test("app"));
    assert!(
        out.contains("is not served: another package of the program")
            && out.contains("is also named `leaf`"),
        "{out}"
    );
}
