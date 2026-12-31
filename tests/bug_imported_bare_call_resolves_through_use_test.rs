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

//! A bare call of a function the file imports by `use` names the imported declaration, never a
//! same-named function of another module.
//!
//! Two modules each declare a `pub fn pack` with the same arity but different integer widths; two
//! other modules each import one of them (`use crate::pa::pack`) and call it with literals. IR
//! lowering resolved the bare callee against the library-wide registry, whose bare key holds
//! whichever `pack` was merged last, so the numeric solver typed one importer's literals by the
//! other module's formals (`pack(16777217_u32, 0_u64, 0_u64)` for a `(u32, u32, u8)` import, or
//! `5000000000_u32` the other way round) and rustc refused it with E0308. Each import now resolves
//! through the file's `use`, in either module order and in library mode.

use std::fs;
use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

const WJ: &str = env!("CARGO_BIN_EXE_wj");

/// `(u32, u32, u8)`: the narrow declaration.
const NARROW: &str = r#"pub fn pack(count: u32, size: u32, width: u8) -> u64 {
    (count as u64) * 1000 + (size as u64) * 10 + (width as u64)
}
"#;

/// `(u32, u64, u64)`: the wide declaration.
const WIDE: &str = r#"pub fn pack(count: u32, lo: u64, hi: u64) -> u64 {
    (count as u64) + lo + hi
}
"#;

const WANT: &str = "16777217000 5000000003\n";

/// The modules of one layout: `narrow` and `wide` declare `pack`; `uses_narrow` and `uses_wide` import it.
struct Layout {
    narrow: &'static str,
    wide: &'static str,
    uses_narrow: &'static str,
    uses_wide: &'static str,
}

impl Layout {
    fn files(&self) -> Vec<(String, String)> {
        vec![
            (format!("{}.wj", self.narrow), NARROW.to_string()),
            (format!("{}.wj", self.wide), WIDE.to_string()),
            (
                format!("{}.wj", self.uses_narrow),
                format!(
                    "use crate::{}::pack\n\npub fn run_narrow() -> u64 {{\n    pack(16777217, 0, 0)\n}}\n",
                    self.narrow
                ),
            ),
            (
                format!("{}.wj", self.uses_wide),
                format!(
                    "use crate::{}::pack\n\npub fn run_wide() -> u64 {{\n    pack(1, 5000000000, 2)\n}}\n",
                    self.wide
                ),
            ),
        ]
    }

    fn main_wj(&self) -> String {
        format!(
            "mod pa\nmod pb\nmod pc\nmod pd\nfn main() {{\n    println(\"${{{}::run_narrow()}} ${{{}::run_wide()}}\")\n}}\n",
            self.uses_narrow, self.uses_wide
        )
    }
}

/// `pa` declares the narrow `pack`, so the wide one in `pb` was the bare key's last writer.
const NARROW_FIRST: Layout = Layout {
    narrow: "pa",
    wide: "pb",
    uses_narrow: "pd",
    uses_wide: "pc",
};

/// `pa` declares the wide `pack`, so the narrow one in `pb` was the bare key's last writer.
const WIDE_FIRST: Layout = Layout {
    narrow: "pb",
    wide: "pa",
    uses_narrow: "pc",
    uses_wide: "pd",
};

fn write_files(dir: &Path, files: &[(String, String)]) {
    fs::create_dir_all(dir).unwrap();
    for (name, body) in files {
        fs::write(dir.join(name), body).unwrap();
    }
}

fn generated_sources(out: &Path) -> String {
    let mut names: Vec<_> = fs::read_dir(out)
        .map(|d| d.filter_map(|e| e.ok()).map(|e| e.path()).collect())
        .unwrap_or_default();
    names.sort();
    names
        .iter()
        .filter(|p| p.extension().is_some_and(|x| x == "rs"))
        .map(|p| {
            format!(
                "--- {} ---\n{}",
                p.display(),
                fs::read_to_string(p).unwrap_or_default()
            )
        })
        .collect()
}

fn wj_build(args: &[&str], src: &Path, out: &Path) {
    let b = Command::new(WJ)
        .arg("build")
        .args(args)
        .args(["--no-cargo", "--no-lint", "-o"])
        .arg(out)
        .arg(src)
        .output()
        .expect("wj build");
    assert!(
        b.status.success(),
        "wj build failed:\n{}",
        String::from_utf8_lossy(&b.stderr)
    );
}

fn rustc(out: &Path, root: &str, crate_type: &str, bin: &Path) {
    let c = Command::new("rustc")
        .arg(out.join(root))
        .args([
            "--edition",
            "2021",
            "-A",
            "warnings",
            "--crate-type",
            crate_type,
            "-o",
        ])
        .arg(bin)
        .output()
        .expect("rustc");
    assert!(
        c.status.success(),
        "generated Rust does not compile:\n{}\n{}",
        String::from_utf8_lossy(&c.stderr),
        generated_sources(out)
    );
}

/// Program build: the interpreter and the compiled binary print the same thing.
fn assert_both_engines(layout: &Layout) {
    let tmp = TempDir::new().unwrap();
    let src = tmp.path().join("src");
    let mut files = layout.files();
    files.push(("main.wj".to_string(), layout.main_wj()));
    write_files(&src, &files);

    let o = Command::new(WJ)
        .args(["run", "--interpret", "--no-lint"])
        .arg(src.join("main.wj"))
        .output()
        .expect("wj run --interpret");
    assert!(
        o.status.success(),
        "interpreter failed:\n{}",
        String::from_utf8_lossy(&o.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&o.stdout),
        WANT,
        "interpreter output"
    );

    let out = tmp.path().join("out");
    wj_build(&[], &src, &out);
    let bin = tmp.path().join("prog");
    rustc(&out, "main.rs", "bin", &bin);
    let r = Command::new(&bin).output().unwrap();
    assert!(r.status.success());
    assert_eq!(String::from_utf8_lossy(&r.stdout), WANT, "compiled output");
}

fn assert_library_builds(layout: &Layout) {
    let tmp = TempDir::new().unwrap();
    let src = tmp.path().join("lib");
    write_files(&src, &layout.files());
    let out = tmp.path().join("out");
    wj_build(&["--library", "--module-file"], &src, &out);
    rustc(&out, "mod.rs", "lib", &tmp.path().join("libpack.rlib"));
}

#[test]
fn narrow_declared_first_import_keeps_its_literal_widths() {
    assert_both_engines(&NARROW_FIRST);
}

#[test]
fn wide_declared_first_import_keeps_its_literal_widths() {
    assert_both_engines(&WIDE_FIRST);
}

/// Whole-crate library build (`--library --module-file`).
#[test]
fn library_build_keeps_each_import_literal_widths() {
    assert_library_builds(&NARROW_FIRST);
    assert_library_builds(&WIDE_FIRST);
}
