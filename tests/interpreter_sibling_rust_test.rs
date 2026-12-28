//! A package's Rust half that uses the Rust half of another Windjammer package its `Cargo.toml`
//! declares, under `wj test --interpret` (docs/design/interp-package-rust-half.md).
//!
//! The oracle is the compiled loop over the same packages, where Cargo links the real crates. Every
//! case also runs with a wrong expectation, which has to fail.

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

fn wj(dir: &Path, args: &[&str]) -> Output {
    Command::new(WJ)
        .args(args)
        .current_dir(dir)
        .env_remove("WJ_CAPS")
        .env_remove("WJ_AGENT")
        .output()
        .unwrap()
}

fn interpret(dir: &Path) -> Output {
    wj(dir, &["test", "--interpret", "tests"])
}

/// The compiled loop: every package that has Windjammer sources is generated, then Cargo builds the
/// tests against the real crates.
fn compiled(dir: &Path, with: &[&Path]) -> Output {
    for package in with.iter().chain([&dir]) {
        let _ = std::fs::remove_dir_all(package.join("gen"));
        let build = [
            "build",
            "src",
            "-o",
            "gen",
            "--library",
            "--module-file",
            "--no-cargo",
            "--no-generate-cargo-toml",
            "--no-lint",
        ];
        let t = wj(package, &build);
        assert!(t.status.success(), "transpile failed\n{}", text(&t));
    }
    wj(dir, &["test", "--compiled", "tests"])
}

/// A package named `name`: `deps` are the packages next to it that both manifests declare.
struct Package {
    dir: PathBuf,
}

fn package(root: &Path, name: &str, deps: &[&str], lib: &str) -> Package {
    let dir = root.join(name);
    let mut manifest = format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\n\n[lib]\n");
    let mut cargo = format!(
        "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n\
         [lib]\npath = \"lib.rs\"\n\n[dependencies]\n"
    );
    manifest.push_str("\n[dependencies]\n");
    let mut grants = "\n[capabilities]\nffi = true\n".to_string();
    for dep in deps {
        let line = format!("{dep} = {{ path = \"../{dep}\" }}\n");
        manifest.push_str(&line);
        cargo.push_str(&line);
        grants.push_str(&format!(
            "\n[capabilities.dependencies.{dep}]\nffi = true\n"
        ));
    }
    write(&dir.join("wj.toml"), &(manifest + &grants));
    write(&dir.join("Cargo.toml"), &cargo);
    write(&dir.join("lib.rs"), lib);
    Package { dir }
}

impl Package {
    fn file(self, path: &str, body: &str) -> Self {
        write(&self.dir.join(path), body);
        self
    }

    fn cargo(self, from: &str, to: &str) -> Self {
        self.edit("Cargo.toml", from, to)
    }

    fn edit(self, path: &str, from: &str, to: &str) -> Self {
        let file = self.dir.join(path);
        let body = std::fs::read_to_string(&file).unwrap();
        assert!(body.contains(from), "`{from}` not in {path}");
        write(&file, &body.replace(from, to));
        self
    }
}

const RUST_ONLY: &str = "pub mod ffi;\n";
const HYBRID: &str = "pub mod ffi;\ninclude!(\"gen/mod.rs\");\n";

/// `a`: its `extern fn a_answer` is `body` in Rust, its tests expect `want` and need no Rust.
fn user(root: &Path, deps: &[&str], uses: &str, body: &str, want: i64) -> Package {
    package(root, "a", deps, HYBRID)
        .file(
            "ffi/mod.rs",
            &format!("{uses}\n\n#[no_mangle]\npub extern \"C\" fn a_answer() -> i64 {{\n    {body}\n}}\n"),
        )
        .file("src/mod.wj", "pub mod sum\n")
        .file(
            "src/sum.wj",
            "extern fn a_answer() -> i64\n\npub fn answer() -> i64 {\n    a_answer()\n}\n",
        )
        .file(
            "tests/a_test.wj",
            &format!(
                "use std::test\nuse crate::sum::answer\n\n@test\nfn the_sibling_answers() {{\n    \
                 assert_eq(answer(), {want})\n}}\n\n@test\nfn needs_no_rust() {{\n    \
                 assert_eq(1 + 1, 2)\n}}\n"
            ),
        )
}

const ANSWER_42: &str = "#[no_mangle]\npub extern \"C\" fn b_answer() -> i64 {\n    42\n}\n";

/// `b` with a Rust half and a Windjammer half that calls it.
fn both_halves(root: &Path) -> Package {
    package(root, "b", &[], HYBRID)
        .file("ffi/mod.rs", ANSWER_42)
        .file("src/mod.wj", "pub mod known\n")
        .file(
            "src/known.wj",
            "extern fn b_answer() -> i64\n\npub fn known() -> i64 {\n    b_answer()\n}\n",
        )
}

/// Both tests pass; with the wrong answer expected, one of them fails.
fn passes_interpreted(a: &Package, want: i64) {
    let o = interpret(&a.dir);
    assert!(
        o.status.success() && text(&o).contains("2 passed"),
        "{}",
        text(&o)
    );
    wrong_answer_fails(a, want, interpret);
}

fn wrong_answer_fails(a: &Package, want: i64, run: impl Fn(&Path) -> Output) {
    let test = a.dir.join("tests/a_test.wj");
    let good = std::fs::read_to_string(&test).unwrap();
    let anchor = format!("answer(), {want})");
    assert!(good.contains(&anchor));
    write(
        &test,
        &good.replace(&anchor, &format!("answer(), {})", want + 1)),
    );
    let o = run(&a.dir);
    let out = text(&o);
    assert!(
        !o.status.success() && out.contains("the_sibling_answers"),
        "{out}"
    );
    assert!(!out.contains("E0433"), "{out}");
    write(&test, &good);
}

#[test]
fn a_sibling_with_only_rust_is_linked() {
    let tmp = tempfile::TempDir::new().unwrap();
    package(tmp.path(), "b", &[], RUST_ONLY).file("ffi/mod.rs", ANSWER_42);
    let a = user(
        tmp.path(),
        &["b"],
        "use b::ffi::b_answer;",
        "b_answer() + 1",
        43,
    );
    passes_interpreted(&a, 43);
    let o = compiled(&a.dir, &[]);
    assert!(o.status.success(), "{}", text(&o));
}

#[test]
fn a_sibling_with_both_halves_is_linked_and_still_serves_its_own_externs() {
    let tmp = tempfile::TempDir::new().unwrap();
    let b = both_halves(tmp.path());
    let a = user(
        tmp.path(),
        &["b"],
        "use b::ffi::b_answer;",
        "b_answer() + 1",
        43,
    )
    .edit(
        "src/sum.wj",
        "extern fn",
        "use b::known::known\n\nextern fn",
    )
    .edit("src/sum.wj", "    a_answer()", "    a_answer() + known()");
    let a = a.edit("tests/a_test.wj", "answer(), 43)", "answer(), 85)");
    passes_interpreted(&a, 85);
    let o = compiled(&a.dir, &[&b.dir]);
    assert!(o.status.success(), "{}", text(&o));
}

#[test]
fn two_siblings_are_linked() {
    let tmp = tempfile::TempDir::new().unwrap();
    let b = both_halves(tmp.path());
    package(
        tmp.path(),
        "c",
        &[],
        "mod inner;\npub use inner::ten;\npub fn one() -> i64 {\n    1\n}\n",
    )
    .file("inner.rs", "pub fn ten() -> i64 {\n    10\n}\n");
    let a = user(
        tmp.path(),
        &["b", "c"],
        "use b::ffi;",
        "ffi::b_answer() + c::ten() + c::one()",
        53,
    );
    passes_interpreted(&a, 53);
    let o = compiled(&a.dir, &[&b.dir]);
    assert!(o.status.success(), "{}", text(&o));
}

/// `b` is reached only through Rust (its module is no `extern fn` of any `.wj` file), and uses `c`.
#[test]
fn a_sibling_of_a_sibling_is_linked() {
    let tmp = tempfile::TempDir::new().unwrap();
    package(tmp.path(), "c", &[], "pub mod base;\n").file("base.rs", "pub const BASE: i64 = 40;\n");
    let b = package(
        tmp.path(),
        "b",
        &["c"],
        "pub mod steps;\ninclude!(\"gen/mod.rs\");\n",
    )
    .file(
        "steps.rs",
        "pub fn up(n: i64) -> i64 {\n    c::base::BASE + n\n}\n",
    )
    .file("src/mod.wj", "pub mod plain\n")
    .file("src/plain.wj", "pub fn two() -> i64 {\n    2\n}\n");
    let a = user(tmp.path(), &["b"], "use b::steps::up;", "up(2)", 42);
    passes_interpreted(&a, 42);
    let o = compiled(&a.dir, &[&b.dir]);
    assert!(o.status.success(), "{}", text(&o));
}

/// The sibling's modules use each other, and the packages have features and target tables: the link
/// is a dependency like any other.
#[test]
fn a_sibling_brings_the_modules_its_rust_uses_with_the_features_asked_for() {
    let tmp = tempfile::TempDir::new().unwrap();
    let b = package(
        tmp.path(),
        "b",
        &[],
        "pub mod steps;\nmod base;\nmod one;\npub use one::ONE;\ninclude!(\"gen/mod.rs\");\n",
    )
    .file(
        "steps.rs",
        "#[cfg(feature = \"big\")]\npub fn up(n: i64) -> i64 {\n    crate::base::BASE + n\n}\n",
    )
    .file("base.rs", "pub const BASE: i64 = 40;\n")
    .file("one.rs", "pub const ONE: i64 = 1;\n")
    .file("src/mod.wj", "pub mod plain\n")
    .file("src/plain.wj", "pub fn two() -> i64 {\n    2\n}\n")
    .cargo(
        "[dependencies]\n",
        "[features]\nbig = []\n\n[dependencies]\n",
    );
    let a = user(
        tmp.path(),
        &["b"],
        "use b::{steps::up, ONE};",
        "up(2) + ONE",
        43,
    )
    .cargo(
        "b = { path = \"../b\" }\n",
        "b = { path = \"../b\", features = [\"big\"] }\n\n[features]\ndefault = [\"own\"]\nown = []\n",
    );
    passes_interpreted(&a, 43);
    let o = compiled(&a.dir, &[&b.dir]);
    assert!(o.status.success(), "{}", text(&o));
}

/// The names come from the manifests: a renamed dependency by its key, any other by its library.
#[test]
fn a_sibling_goes_by_the_name_the_manifests_give_it() {
    for (from, to, uses) in [
        (
            "b = { path",
            "bee = { package = \"b\", path",
            "use bee::ffi::b_answer;",
        ),
        ("b = { path", "b = { path", "use b_core::ffi::b_answer;"),
    ] {
        let tmp = tempfile::TempDir::new().unwrap();
        let b = package(tmp.path(), "b", &[], RUST_ONLY).file("ffi/mod.rs", ANSWER_42);
        if uses.contains("b_core") {
            b.cargo("[lib]\n", "[lib]\nname = \"b_core\"\n");
        }
        let a = user(tmp.path(), &["b"], uses, "b_answer() + 1", 43).cargo(from, to);
        passes_interpreted(&a, 43);
    }
}

/// A module the sibling keeps private is refused as Cargo refuses it, and the run says why.
#[test]
fn a_private_module_of_a_sibling_is_refused() {
    let tmp = tempfile::TempDir::new().unwrap();
    let b = both_halves(tmp.path()).edit("lib.rs", "pub mod ffi", "mod ffi");
    let a = user(
        tmp.path(),
        &["b"],
        "use b::ffi::b_answer;",
        "b_answer() + 1",
        43,
    );
    let out = text(&interpret(&a.dir));
    assert!(
        out.contains("status Some(1)") && out.contains("E0433"),
        "{out}"
    );
    let why = out
        .lines()
        .find(|l| l.starts_with("warning:") && l.contains("`b::ffi`"));
    assert!(why.is_some_and(|l| l.contains("without `pub`")), "{out}");
    let o = compiled(&a.dir, &[&b.dir]);
    assert!(
        !o.status.success() && text(&o).contains("E0603"),
        "{}",
        text(&o)
    );
}

/// What the sibling's Windjammer half generates is not Rust the host has.
#[test]
fn generated_code_of_a_sibling_is_named_in_the_error() {
    let tmp = tempfile::TempDir::new().unwrap();
    both_halves(tmp.path());
    let a = user(
        tmp.path(),
        &["b"],
        "use b::known::known;",
        "known() + 1",
        43,
    );
    let out = text(&interpret(&a.dir));
    assert!(!out.contains("status Some(0)"), "{out}");
    assert!(
        out.lines()
            .any(|l| l.starts_with("warning:") && l.contains("`b::known`")),
        "{out}"
    );
}

/// Projects whose packages share a name run at the same time: each gets its own Rust.
#[test]
fn projects_of_one_name_do_not_share_their_rust() {
    let tmp = tempfile::TempDir::new().unwrap();
    let projects: Vec<Package> = [51, 61, 71]
        .iter()
        .map(|n| {
            let root = tmp.path().join(n.to_string());
            let answer = ANSWER_42.replace("42", &n.to_string());
            package(&root, "b", &[], RUST_ONLY).file("ffi/mod.rs", &answer);
            user(
                &root,
                &["b"],
                "use b::ffi::b_answer;",
                "b_answer() + 1",
                n + 1,
            )
        })
        .collect();
    let runs: Vec<Output> = std::thread::scope(|s| {
        let started: Vec<_> = projects
            .iter()
            .map(|a| s.spawn(|| interpret(&a.dir)))
            .collect();
        started.into_iter().map(|t| t.join().unwrap()).collect()
    });
    for o in &runs {
        assert!(o.status.success(), "{}", text(o));
    }
}

/// An edit of the sibling's Rust is seen by the next run.
#[test]
fn an_edit_of_the_sibling_rebuilds_the_host() {
    let tmp = tempfile::TempDir::new().unwrap();
    let b = package(tmp.path(), "b", &[], RUST_ONLY).file("ffi/mod.rs", ANSWER_42);
    let a = user(
        tmp.path(),
        &["b"],
        "use b::ffi::b_answer;",
        "b_answer() + 1",
        43,
    );
    let o = interpret(&a.dir);
    assert!(o.status.success(), "{}", text(&o));
    b.edit("ffi/mod.rs", "42", "41");
    let o = interpret(&a.dir);
    assert!(
        !o.status.success() && text(&o).contains("42"),
        "{}",
        text(&o)
    );
}

/// `env!("CARGO_MANIFEST_DIR")` is the package the file belongs to, in the user and in the sibling.
#[test]
fn a_rust_half_finds_the_files_of_its_own_package() {
    let read = |file: &str| {
        format!(
            "std::fs::read_to_string(concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/{file}\"))\
             .map_or(0, |t| t.trim().parse::<i64>().unwrap())"
        )
    };
    let tmp = tempfile::TempDir::new().unwrap();
    package(tmp.path(), "b", &[], RUST_ONLY)
        .file("size.txt", "40\n")
        .file(
            "ffi/mod.rs",
            &format!("pub fn size() -> i64 {{\n    {}\n}}\n", read("size.txt")),
        );
    let body = format!("b::ffi::size() + {}", read("own.txt"));
    let a = user(tmp.path(), &["b"], "", &body, 43).file("own.txt", "3\n");
    passes_interpreted(&a, 43);
    let o = compiled(&a.dir, &[]);
    assert!(o.status.success(), "{}", text(&o));
}
