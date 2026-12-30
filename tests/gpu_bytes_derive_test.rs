//! `@derive(GpuBytes)` (docs/design/gpu-bytes-derive.md): a struct gets `to_bytes()` only when it asks for it, and
//! `wj check`, `wj build` and both run engines agree on which structs have it and on the bytes it gives.

#[path = "common/scratch.rs"]
mod scratch;
use scratch::Scratch;
use std::path::Path;
use std::process::{Command, Output};

const WJ: &str = env!("CARGO_BIN_EXE_wj");

fn wj(dir: &Path, args: &[&str]) -> Output {
    Command::new(WJ)
        .args(args)
        .current_dir(dir)
        .env("NO_COLOR", "1")
        .env_remove("WJ_AGENT")
        .env_remove("WJ_ERROR_FORMAT")
        .env_remove("WJ_PROGRESS")
        .output()
        .unwrap()
}

fn text(o: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
}

fn project(tag: &str, src: &str) -> Scratch {
    let d = Scratch::new(tag);
    std::fs::write(d.join("main.wj"), src).unwrap();
    d
}

/// Every generated `.rs` file under `dir`, concatenated.
fn generated_rust(dir: &Path) -> String {
    let mut out = String::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(d) = todo.pop() {
        for e in std::fs::read_dir(&d).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                todo.push(p);
            } else if p.extension().is_some_and(|x| x == "rs") {
                out.push_str(&std::fs::read_to_string(&p).unwrap());
            }
        }
    }
    out
}

/// `wj check` refuses the program with `code`, and `wj build` stops on it before generating code.
fn refused_by_check_and_build(tag: &str, src: &str, code: &str) {
    let d = project(tag, src);
    let check = wj(&d, &["check", "main.wj"]);
    assert!(!check.status.success() && text(&check).contains(code), "{tag}: `wj check` must refuse with {code}:\n{}", text(&check));
    let build = wj(&d, &["build", "--no-cargo", "-o", "out", "main.wj"]);
    assert!(!build.status.success() && text(&build).contains(code), "{tag}: `wj build` must refuse with {code}:\n{}", text(&build));
}

const UNIFORMS: &str = r#"@derive(GpuBytes)
pub struct Uniforms {
    pub a: f32,
    pub b: u32,
    pub c: i32,
    pub d: bool,
    pub e: [f32; 4],
}

fn main() {
    let u = Uniforms { a: 1.0, b: 2, c: -1, d: true, e: [0.5, 1.0, 2.0, -1.0] }
    let bytes = u.to_bytes()
    println("{} {:?}", bytes.len(), bytes)
}
"#;

/// The layout pinned byte for byte (little-endian hosts): f32 1.0, u32 2, i32 -1, bool true as a 4-byte u32 1, then
/// the four f32 elements 0.5, 1.0, 2.0, -1.0. Fields in declaration order, native byte order, no padding.
#[cfg(target_endian = "little")]
#[test]
fn gpu_bytes_struct_gives_the_same_pinned_bytes_checked_interpreted_and_compiled() {
    let expected = "32 [0, 0, 128, 63, 2, 0, 0, 0, 255, 255, 255, 255, 1, 0, 0, 0, 0, 0, 0, 63, 0, 0, 128, 63, 0, 0, 0, 64, 0, 0, 128, 191]\n";
    let d = project("gpubytes-pin", UNIFORMS);
    let check = wj(&d, &["check", "main.wj"]);
    assert!(check.status.success(), "`wj check` must accept `.to_bytes()` on a `@derive(GpuBytes)` struct:\n{}", text(&check));
    for engine in ["--interpret", "--compiled"] {
        let run = wj(&d, &["run", engine, "--no-lint", "main.wj"]);
        assert!(run.status.success(), "{engine} failed:\n{}", text(&run));
        assert_eq!(String::from_utf8_lossy(&run.stdout), expected, "{engine}");
    }
}

/// Array elements are references inside the generated loop: a `[bool; N]` and a nested `[[u8; 2]; 2]` must compile
/// and give the same bytes as the interpreter (bools as 4-byte u32s, nested elements in order).
#[test]
fn gpu_bytes_bool_and_nested_arrays_agree_across_engines() {
    let src = r#"@derive(GpuBytes)
pub struct Grid {
    pub flags: [bool; 2],
    pub cells: [[u8; 2]; 2],
}

fn main() {
    let g = Grid { flags: [true, false], cells: [[1, 2], [3, 4]] }
    let bytes = g.to_bytes()
    println("{} {:?}", bytes.len(), bytes)
}
"#;
    let d = project("gpubytes-nested", src);
    let check = wj(&d, &["check", "main.wj"]);
    assert!(check.status.success(), "`wj check` must accept the nested arrays:\n{}", text(&check));
    let one = if cfg!(target_endian = "little") { "1, 0, 0, 0" } else { "0, 0, 0, 1" };
    let expected = format!("12 [{one}, 0, 0, 0, 0, 1, 2, 3, 4]\n");
    for engine in ["--interpret", "--compiled"] {
        let run = wj(&d, &["run", engine, "--no-lint", "main.wj"]);
        assert!(run.status.success(), "{engine} failed:\n{}", text(&run));
        assert_eq!(String::from_utf8_lossy(&run.stdout), expected, "{engine}");
    }
}

/// A field the derive has no GPU layout for is refused at the derive, by the checker and by the build.
#[test]
fn gpu_bytes_on_a_struct_with_a_string_field_is_refused_with_wj0017() {
    refused_by_check_and_build(
        "gpubytes-bad-field",
        r#"@derive(GpuBytes)
pub struct Label {
    pub size: f32,
    pub text: string,
}

fn main() {
    let l = Label { size: 1.0, text: "hi" }
    println("${l.size}")
}
"#,
        "WJ0017",
    );
}

/// `usize` changes width with the target, so it has no fixed GPU layout either.
#[test]
fn gpu_bytes_on_a_struct_with_a_usize_field_is_refused_with_wj0017() {
    refused_by_check_and_build(
        "gpubytes-usize",
        r#"@derive(GpuBytes)
pub struct Count {
    pub n: usize,
}

fn main() {
    let c = Count { n: 3 }
    println("${c.n}")
}
"#,
        "WJ0017",
    );
}

/// The derive beside a user-written `to_bytes` defines the method twice.
#[test]
fn gpu_bytes_beside_a_user_written_to_bytes_is_refused_with_wj0021() {
    refused_by_check_and_build(
        "gpubytes-dup",
        r#"@derive(GpuBytes)
pub struct Pair {
    pub lo: u32,
    pub hi: u32,
}

impl Pair {
    pub fn to_bytes(self) -> Vec<u8> {
        let mut out: Vec<u8> = Vec::new()
        out.push(self.lo as u8)
        out
    }
}

fn main() {
    let p = Pair { lo: 1, hi: 2 }
    println("${p.to_bytes().len()}")
}
"#,
        "WJ0021",
    );
}

/// Without the derive a struct has no `to_bytes` in any engine: the generated Rust has none, `wj check` reports the
/// call as an unknown method, and the interpreter refuses to run it.
#[test]
fn a_struct_without_gpu_bytes_has_no_to_bytes_in_any_engine() {
    let plain = r#"pub struct Plain {
    pub a: f32,
    pub b: u32,
}

fn main() {
    let p = Plain { a: 1.0, b: 2 }
    println("${p.a} ${p.b}")
}
"#;
    let d = project("gpubytes-none-build", plain);
    let build = wj(&d, &["build", "--no-cargo", "-o", "out", "main.wj"]);
    assert!(build.status.success(), "{}", text(&build));
    let rust = generated_rust(&d.join("out"));
    assert!(rust.contains("struct Plain"), "generated Rust not found:\n{rust}");
    assert!(!rust.contains("fn to_bytes"), "a struct without `@derive(GpuBytes)` must get no `to_bytes`:\n{rust}");

    let calls = project("gpubytes-none-call", &plain.replace("println(\"${p.a} ${p.b}\")", "println(\"${p.to_bytes().len()}\")"));
    let check = wj(&calls, &["check", "main.wj"]);
    assert!(!check.status.success() && text(&check).contains("WJ0015"), "`wj check` must report the unknown method:\n{}", text(&check));
    let run = wj(&calls, &["run", "--interpret", "main.wj"]);
    assert!(!run.status.success(), "the interpreter must not run `.to_bytes()` on a struct without the derive:\n{}", text(&run));
}

/// The derive alone lists no Rust trait: the struct keeps the traits inferred for it (here `Copy`), and no
/// `#[derive(GpuBytes)]` reaches rustc.
#[test]
fn gpu_bytes_alone_keeps_inferred_traits_and_never_reaches_rustc() {
    let d = project(
        "gpubytes-copy",
        r#"@derive(GpuBytes)
pub struct V {
    pub x: f32,
}

fn main() {
    let v = V { x: 2.0 }
    println("${v.to_bytes().len()}")
}
"#,
    );
    let build = wj(&d, &["build", "--no-cargo", "-o", "out", "main.wj"]);
    assert!(build.status.success(), "{}", text(&build));
    let rust = generated_rust(&d.join("out"));
    assert!(!rust.contains("GpuBytes"), "`GpuBytes` is no Rust trait and must not be emitted:\n{rust}");
    let at = rust.find("pub struct V").unwrap_or_else(|| panic!("struct V not generated:\n{rust}"));
    let derive = rust[..at].lines().rev().find(|l| l.starts_with("#[derive(")).unwrap_or("");
    assert!(derive.contains("Copy"), "the inferred `Copy` must stay (derive line `{derive}`):\n{rust}");
    for engine in ["--interpret", "--compiled"] {
        let run = wj(&d, &["run", engine, "--no-lint", "main.wj"]);
        assert!(run.status.success(), "{engine} failed:\n{}", text(&run));
        assert_eq!(String::from_utf8_lossy(&run.stdout), "4\n", "{engine}");
    }
}

/// `GpuBytes` in `@auto(..)` is refused at the struct with WJ0017 by `wj check` and `wj build`, and never reaches rustc
/// as `#[derive(GpuBytes)]`. The machine-applicable fix moves the name to `@derive(GpuBytes)`, after which the program
/// checks clean, builds without `GpuBytes` in the Rust, and `to_bytes` runs.
#[test]
fn gpu_bytes_in_auto_is_refused_with_wj0017_and_fixed_to_derive() {
    let only = r#"@auto(GpuBytes)
pub struct A {
    pub x: f32,
}

fn main() {
    let a = A { x: 2.0 }
    println("${a.x}")
}
"#;
    let listed = only.replace("@auto(GpuBytes)", "@auto(Clone, GpuBytes)");
    for (tag, src, fixed) in [
        ("gpubytes-auto-only", only.to_string(), "@derive(GpuBytes)\n@auto\npub struct A"),
        ("gpubytes-auto-listed", listed, "@derive(GpuBytes)\n@auto(Clone)\npub struct A"),
    ] {
        refused_by_check_and_build(tag, &src, "WJ0017");
        let d = project(&format!("{tag}-fix"), &src);
        let check = wj(&d, &["check", "main.wj"]);
        assert!(
            text(&check).contains("@derive(GpuBytes)") && text(&check).contains("auto-fixable"),
            "{tag}: the diagnostic must carry a machine-applicable fix to `@derive(GpuBytes)`:\n{}",
            text(&check)
        );
        wj(&d, &["check", "--fix", "main.wj"]);
        let after = std::fs::read_to_string(d.join("main.wj")).unwrap();
        assert!(after.contains(fixed), "{tag}: `wj check --fix` must move the name to `@derive(GpuBytes)`:\n{after}");
        std::fs::write(d.join("main.wj"), after.replace("${a.x}", "${a.to_bytes().len()}")).unwrap();
        let recheck = wj(&d, &["check", "main.wj"]);
        assert!(recheck.status.success(), "{tag}: the fixed program must check clean:\n{}", text(&recheck));
        let build = wj(&d, &["build", "--no-cargo", "-o", "out", "main.wj"]);
        assert!(build.status.success(), "{tag}: {}", text(&build));
        let rust = generated_rust(&d.join("out"));
        assert!(!rust.contains("GpuBytes"), "{tag}: `GpuBytes` must not reach rustc:\n{rust}");
        assert!(rust.contains("fn to_bytes"), "{tag}: the fixed struct must get `to_bytes`:\n{rust}");
        let run = wj(&d, &["run", "--interpret", "--no-lint", "main.wj"]);
        assert!(run.status.success(), "{tag}: {}", text(&run));
        assert_eq!(String::from_utf8_lossy(&run.stdout), "4\n", "{tag}");
    }
}
