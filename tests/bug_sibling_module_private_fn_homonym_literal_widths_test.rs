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

//! A bare call of a private function names the declaration in its own module, never a same-named
//! private function of a sibling module.
//!
//! Two sibling modules each declare a private `pack` with the same arity but different integer
//! widths, and each calls its own `pack` with literals. IR lowering resolved the bare callee
//! against the library-wide registry, whose bare key holds whichever module was merged last, so
//! the numeric solver fixed one module's argument literals to the other module's formals
//! (`pack(16777217_u32, 0_u64, 0_u64)` for a `(u32, u32, u8)` declaration). rustc refused it with
//! E0308, or an out-of-range `5000000000_u32` when the order was the other way round. Each
//! module's call now resolves to its own declaration, in either module order and in library mode.

use std::fs;
use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

const WJ: &str = env!("CARGO_BIN_EXE_wj");

/// `(u32, u32, u8)`: the narrow declaration.
const NARROW: &str = r#"fn pack(count: u32, size: u32, width: u8) -> u64 {
    (count as u64) * 1000 + (size as u64) * 10 + (width as u64)
}

pub fn run_narrow() -> u64 {
    pack(16777217, 0, 0)
}
"#;

/// `(u32, u64, u64)`: the wide declaration, called with a literal only `u64` holds.
const WIDE: &str = r#"fn pack(count: u32, lo: u64, hi: u64) -> u64 {
    (count as u64) + lo + hi
}

pub fn run_wide() -> u64 {
    pack(1, 5000000000, 2)
}
"#;

const WANT: &str = "16777217000 5000000003\n";

fn main_wj(narrow: &str, wide: &str) -> String {
    format!("mod {narrow}\nmod {wide}\nfn main() {{\n    println(\"${{{narrow}::run_narrow()}} ${{{wide}::run_wide()}}\")\n}}\n")
}

fn write_files(dir: &Path, files: &[(&str, &str)]) {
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
fn assert_both_engines(narrow: &str, wide: &str) {
    let tmp = TempDir::new().unwrap();
    let src = tmp.path().join("src");
    let main = main_wj(narrow, wide);
    let narrow_file = format!("{narrow}.wj");
    let wide_file = format!("{wide}.wj");
    write_files(
        &src,
        &[
            ("main.wj", &main),
            (&narrow_file, NARROW),
            (&wide_file, WIDE),
        ],
    );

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

/// The narrow module sorts first, so the wide one was the bare key's last writer.
#[test]
fn narrow_module_first_keeps_its_own_literal_widths() {
    assert_both_engines("pa", "pb");
}

/// The wide module sorts first, so the narrow one was the bare key's last writer.
#[test]
fn wide_module_first_keeps_its_own_literal_widths() {
    assert_both_engines("pb", "pa");
}

/// Whole-crate library build (`--library --module-file`), the shape that first showed the bug.
#[test]
fn library_build_keeps_each_module_literal_widths() {
    let tmp = TempDir::new().unwrap();
    let src = tmp.path().join("lib");
    write_files(&src, &[("pa.wj", NARROW), ("pb.wj", WIDE)]);
    let out = tmp.path().join("out");
    wj_build(&["--library", "--module-file"], &src, &out);
    rustc(&out, "mod.rs", "lib", &tmp.path().join("libpack.rlib"));
}
