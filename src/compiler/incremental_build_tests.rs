//! Gate for the library build's incremental parse: a build through a database that has already built the
//! tree must emit exactly what a fresh build of the same tree emits, while reparsing only the edited file.

use super::compilation_pipeline::build_project_incremental;
use crate::compiler_config::CompilerConfig;
use crate::compiler_database::CompilerDatabase;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const SHAPES: &str = "pub struct Point {\n    pub x: int,\n    pub y: int,\n}\n\npub fn origin() -> Point {\n    Point { x: 0, y: 0 }\n}\n";
const MATH_BEFORE: &str =
    "use crate::shapes::Point\n\npub fn manhattan(p: Point) -> int {\n    p.x + p.y\n}\n";
const MATH_AFTER: &str = "use crate::shapes::Point\n\npub fn manhattan(p: Point) -> int {\n    let dx = if p.x < 0 { 0 - p.x } else { p.x }\n    let dy = if p.y < 0 { 0 - p.y } else { p.y }\n    dx + dy\n}\n";
const LABELS: &str = "pub fn label(n: int) -> string {\n    format!(\"#{}\", n)\n}\n";
const LIB: &str = "pub mod shapes\npub mod math\npub mod labels\n";

fn write_project(root: &Path, math: &str) {
    let src = root.join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("lib.wj"), LIB).unwrap();
    std::fs::write(src.join("shapes.wj"), SHAPES).unwrap();
    std::fs::write(src.join("labels.wj"), LABELS).unwrap();
    std::fs::write(src.join("math.wj"), math).unwrap();
}

fn build(db: &mut CompilerDatabase, project: &Path, out: &Path, cache_root: &Path) {
    let config = CompilerConfig {
        cache_root: Some(cache_root.to_path_buf()),
        ..CompilerConfig::default()
    };
    build_project_incremental(
        db,
        &project.join("src"),
        out,
        crate::CompilationTarget::Rust,
        false,
        true,
        &[],
        &config,
    )
    .expect("library builds");
}

/// Every generated `.rs` file under `out`, by path relative to `out`, with its bytes.
fn rust_output(out: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fn walk(dir: &Path, out: &Path, files: &mut BTreeMap<PathBuf, Vec<u8>>) {
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, out, files);
            } else if path.extension().is_some_and(|e| e == "rs") {
                files.insert(
                    path.strip_prefix(out).unwrap().to_path_buf(),
                    std::fs::read(&path).unwrap(),
                );
            }
        }
    }
    let mut files = BTreeMap::new();
    walk(out, out, &mut files);
    files
}

#[test]
fn warm_build_after_edit_matches_fresh_build_byte_for_byte() {
    let tmp = tempfile::tempdir().unwrap();
    let project = tmp.path().join("proj");
    let cache = tmp.path().join("cache");
    write_project(&project, MATH_BEFORE);

    // cold build: every file parsed
    let mut db = CompilerDatabase::new();
    let cold_out = tmp.path().join("cold");
    build(&mut db, &project, &cold_out, &cache);
    let cold_parses = db.parse_runs();
    assert!(
        cold_parses >= 4,
        "the cold build parses every file, parsed {cold_parses}"
    );
    let cold = rust_output(&cold_out);
    assert!(!cold.is_empty(), "the build emits Rust");

    // edit one function body, then build again through the same database
    std::fs::write(project.join("src/math.wj"), MATH_AFTER).unwrap();
    let warm_out = tmp.path().join("warm");
    build(&mut db, &project, &warm_out, &cache);
    assert_eq!(
        db.parse_runs(),
        cold_parses + 1,
        "only the edited file is parsed again"
    );
    let warm = rust_output(&warm_out);

    // a fresh database (and a fresh cache) building the edited tree
    let fresh_out = tmp.path().join("fresh");
    build(
        &mut CompilerDatabase::new(),
        &project,
        &fresh_out,
        &tmp.path().join("fresh_cache"),
    );
    let fresh = rust_output(&fresh_out);

    assert_ne!(
        cold, fresh,
        "the edit changes the emitted Rust, so a stale parse would show"
    );
    assert_eq!(
        warm.keys().collect::<Vec<_>>(),
        fresh.keys().collect::<Vec<_>>()
    );
    for (path, bytes) in &fresh {
        assert!(
            warm[path] == *bytes,
            "{} differs between the warm build and a fresh build of the edited tree",
            path.display()
        );
    }

    // the unchanged tree built cold by a fresh database emits what the first cold build emitted
    write_project(&project, MATH_BEFORE);
    let recold_out = tmp.path().join("recold");
    build(
        &mut CompilerDatabase::new(),
        &project,
        &recold_out,
        &tmp.path().join("recold_cache"),
    );
    assert_eq!(rust_output(&recold_out), cold);
}
