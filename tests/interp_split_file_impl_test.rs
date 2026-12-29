//! A script inside a package that imports a type from the package's crate sees every `impl` of that type, wherever in
//! the crate the impl is declared. `impl World { .. }` in `src/world_impl.wj` belongs to `World` (declared in
//! `src/world.wj`) even though the script never names `world_impl`: `wj check` accepts the program, so
//! `wj run --interpret tests/t.wj` must run it instead of failing with "cannot resolve `World::new`".

use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};

const WJ: &str = env!("CARGO_BIN_EXE_wj");

const MAIN: &str = "use crate::world::World\n\nfn main() {\n    println(\"${World::new()}\")\n}\n";

fn write(dir: &Path, rel: &str, text: &str) {
    let p = dir.join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, text).unwrap();
}

/// A package whose crate root (`root_file`) declares `world` (the type) and `world_impl` (its inherent impl).
fn split_package(dir: &Path, root_file: &str, extra_modules: &[&str]) {
    write(
        dir,
        "wj.toml",
        "[package]\nname = \"p\"\nversion = \"0.1.0\"\n",
    );
    let mut decls = String::from("pub mod world\npub mod world_impl\n");
    for m in extra_modules {
        decls.push_str(&format!("pub mod {m}\n"));
    }
    write(dir, root_file, &decls);
    write(dir, "src/world.wj", "pub struct World {}\n");
    write(
        dir,
        "src/world_impl.wj",
        "use crate::world::World\n\nimpl World {\n    pub fn new() -> i32 {\n        1\n    }\n}\n",
    );
}

fn wj(dir: &Path, args: &[&str]) -> (i32, String, String) {
    let o = Command::new(WJ)
        .args(args)
        .current_dir(dir)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    (
        o.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&o.stdout).to_string(),
        String::from_utf8_lossy(&o.stderr).to_string(),
    )
}

fn run_script(dir: &Path, script: &str) -> (i32, String, String) {
    wj(dir, &["run", "--interpret", script])
}

#[test]
fn an_inherent_impl_in_a_file_the_script_never_names_is_found() {
    let d = tempfile::tempdir().unwrap();
    split_package(d.path(), "src/mod.wj", &[]);
    write(d.path(), "tests/t.wj", MAIN);
    let (code, out, err) = wj(d.path(), &["check"]);
    assert_eq!(code, 0, "wj check accepts the program:\n{out}{err}");
    let (code, out, err) = run_script(d.path(), "tests/t.wj");
    assert_eq!((code, out.as_str()), (0, "1\n"), "stderr:\n{err}");
}

#[test]
fn the_same_holds_under_a_lib_wj_crate_root() {
    let d = tempfile::tempdir().unwrap();
    split_package(d.path(), "src/lib.wj", &[]);
    write(d.path(), "tests/t.wj", MAIN);
    let (code, out, err) = run_script(d.path(), "tests/t.wj");
    assert_eq!((code, out.as_str()), (0, "1\n"), "stderr:\n{err}");
}

#[test]
fn a_trait_impl_in_a_third_file_is_found() {
    let d = tempfile::tempdir().unwrap();
    split_package(d.path(), "src/mod.wj", &["world_display"]);
    write(
        d.path(),
        "src/world_display.wj",
        "use std::fmt::Display\nuse std::fmt::Formatter\nuse std::fmt::Result\nuse crate::world::World\n\nimpl Display for World {\n    fn fmt(self, f: &mut Formatter) -> Result {\n        write!(f, \"a world\")\n    }\n}\n",
    );
    write(
        d.path(),
        "tests/t.wj",
        "use crate::world::World\n\nfn main() {\n    let w = World {}\n    println(\"${World::new()} ${w}\")\n}\n",
    );
    let (code, out, err) = wj(d.path(), &["check"]);
    assert_eq!(code, 0, "wj check accepts the program:\n{out}{err}");
    let (code, out, err) = run_script(d.path(), "tests/t.wj");
    assert_eq!((code, out.as_str()), (0, "1 a world\n"), "stderr:\n{err}");
}

/// The package's modules are mounted only for a script that reaches the package's crate: a script that imports
/// nothing from it still runs alone, even beside a module that does not parse.
#[test]
fn a_script_that_reaches_nothing_of_the_crate_loads_nothing_more() {
    let d = tempfile::tempdir().unwrap();
    split_package(d.path(), "src/mod.wj", &[]);
    write(d.path(), "src/broken.wj", "pub fn oops( {\n");
    write(
        d.path(),
        "tests/alone.wj",
        "fn main() {\n    println(\"alone\")\n}\n",
    );
    let (code, out, err) = run_script(d.path(), "tests/alone.wj");
    assert_eq!((code, out.as_str()), (0, "alone\n"), "stderr:\n{err}");
}
