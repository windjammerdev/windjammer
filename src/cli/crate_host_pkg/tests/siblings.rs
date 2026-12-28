//! The sibling Windjammer packages a package's Rust half names: which are linked into the crate
//! host, and how.

use super::*;

/// A Windjammer-only package `name` (no Cargo manifest of its own) that defines `pub struct
/// Key`.
fn sibling(root: &Path, name: &str) {
    write(
        &root.join(name).join("wj.toml"),
        &format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\n"),
    );
    write(
        &root.join(name).join("src/lib.wj"),
        "pub struct Key {\n    pub id: u32,\n}\n",
    );
    // the crate the build of the package generated
    generated_crate(root, name, &name.replace('-', "_"));
}

/// A hybrid package `app` whose wj.toml declares `deps` (path dependencies) and whose
/// `ffi/store.rs` is `store_rs`.
fn app_with(root: &Path, deps: &[&str], store_rs: &str) -> PathBuf {
    let app = root.join("app");
    let declared: String = deps
        .iter()
        .map(|d| format!("{d} = {{ path = \"../{d}\" }}\n"))
        .collect();
    write(
        &app.join("wj.toml"),
        &format!("[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n[dependencies]\n{declared}"),
    );
    write(
        &app.join("Cargo.toml"),
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    write(&app.join("src/lib.rs"), "mod ffi;\n");
    write(&app.join("src/ffi/mod.rs"), "pub mod store;\n");
    write(&app.join("src/ffi/store.rs"), store_rs);
    write(
        &app.join("src/store.wj"),
        "extern fn next_id(id: u32) -> u32\n\npub fn bump(id: \
        u32) -> u32 {\n    next_id(id)\n}\n",
    );
    app
}

const NEXT_ID_VIA: &str = "#[no_mangle]\npub extern \"C\" fn next_id(id: u32) -> u32 {\n    \
    let k = KEY { id };\n    k.id + 1\n}\n";

/// The `[dependencies]` of the one host crate `collect` writes for `app`.
fn host_cargo_toml(app: &Path) -> String {
    let halves = collect(app, &unbridged);
    assert_eq!(halves.crates.len(), 1, "{:?}", halves.unserved);
    // as the host build writes it: the siblings' `gen/` crates exist, and are linked as the
    // packages they declare
    let host = tempfile::tempdir().unwrap();
    halves.write(host.path()).unwrap();
    std::fs::read_to_string(
        host.path()
            .join("pkgs")
            .join(&halves.crates[0].dir_name)
            .join("Cargo.toml"),
    )
    .unwrap()
}

#[test]
fn a_declared_sibling_the_rust_half_names_is_a_host_dependency() {
    let tmp = tempfile::tempdir().unwrap();
    sibling(tmp.path(), "types");
    let app = app_with(
        tmp.path(),
        &["types"],
        &format!("use types::Key;\n{}", NEXT_ID_VIA.replace("KEY", "Key")),
    );
    let cargo = host_cargo_toml(&app);
    let dep = host_dep(&cargo, "types").unwrap_or_else(|| panic!("{cargo}"));
    assert_eq!(
        dep["path"].as_str(),
        Some(gen_path(tmp.path(), "types").as_str()),
        "{cargo}"
    );
}

#[test]
fn a_sibling_that_is_not_declared_or_only_mentioned_is_not_a_host_dependency() {
    let tmp = tempfile::tempdir().unwrap();
    sibling(tmp.path(), "types");
    sibling(tmp.path(), "other");
    sibling(tmp.path(), "unused");
    // `other` sits next to `app` but wj.toml does not declare it; `unused` is declared but only
    // named in a comment and a string; `types` is the one the code uses
    let rs = format!(
        "// use other::Key;\n// use unused::Key;\nuse types::Key;\n{}\npub const \
        NOTE: &str = \"unused::Key other::Key\";\n",
        NEXT_ID_VIA.replace("KEY", "Key")
    );
    let app = app_with(tmp.path(), &["types", "unused"], &rs);
    let cargo = host_cargo_toml(&app);
    assert!(host_dep(&cargo, "types").is_some(), "{cargo}");
    assert!(
        !cargo.contains("other") && !cargo.contains("unused"),
        "{cargo}"
    );
}

#[test]
fn two_siblings_defining_one_name_are_told_apart_by_the_path_the_code_writes() {
    let tmp = tempfile::tempdir().unwrap();
    sibling(tmp.path(), "types");
    sibling(tmp.path(), "shapes");
    let app = app_with(
        tmp.path(),
        &["types", "shapes"],
        &format!("use shapes::Key;\n{}", NEXT_ID_VIA.replace("KEY", "Key")),
    );
    let cargo = host_cargo_toml(&app);
    assert!(host_dep(&cargo, "shapes").is_some(), "{cargo}");
    assert!(host_dep(&cargo, "types").is_none(), "{cargo}");
}

/// What the compiled build writes for a sibling's `gen/Cargo.toml`: the crate is named with `-`
/// mapped to `_`.
fn generated_crate(root: &Path, dir: &str, crate_name: &str) {
    write(
        &root.join(dir).join("gen/Cargo.toml"),
        &format!(
            "[package]\nname = \"{crate_name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n{}",
            crate::project_paths::generated_marker_section()
        ),
    );
}

/// The `path` a host Cargo.toml must give for the `gen/` of `root/dir`: the form the compiled
/// build writes (forward slashes, no `\\?\` prefix), whatever the platform.
fn gen_path(root: &Path, dir: &str) -> String {
    let gen = std::fs::canonicalize(root.join(dir)).unwrap().join("gen");
    crate::cargo_toml::dependency_management::sanitize_path_for_toml(&gen)
}

/// The `[dependencies]` entry `key` of the package crate manifest `cargo`.
fn host_dep(cargo: &str, key: &str) -> Option<toml::Value> {
    host_deps(cargo, |k| k == key).pop()
}

/// The `[dependencies]` entries of the package crate manifest `cargo` whose keys `keep`.
fn host_deps(cargo: &str, keep: impl Fn(&str) -> bool) -> Vec<toml::Value> {
    let parsed: toml::Value = cargo
        .parse()
        .unwrap_or_else(|e| panic!("not valid TOML ({e}): {cargo}"));
    parsed
        .get("dependencies")
        .and_then(|d| d.as_table())
        .map(|d| {
            d.iter()
                .filter(|(k, _)| keep(k))
                .map(|(_, v)| v.clone())
                .collect()
        })
        .unwrap_or_default()
}

#[test]
fn a_sibling_directory_with_a_character_debug_escapes_is_linked_by_a_valid_toml_path() {
    // U+0301 (a combining accent) is written `\u{301}` by `{:?}`, which TOML does not accept
    let tmp = tempfile::tempdir().unwrap();
    let dir = "ty\u{301}pes";
    sibling(tmp.path(), dir);
    let sib = Sibling {
        key: "types".into(),
        dir: std::fs::canonicalize(tmp.path().join(dir)).unwrap(),
    };
    let line = sibling_table(&sib).unwrap();
    let parsed: toml::Value = line
        .parse()
        .unwrap_or_else(|e| panic!("not valid TOML ({e}): {line}"));
    let path = parsed["dependencies"]["types"]["path"].as_str().unwrap();
    assert!(path.ends_with("ty\u{301}pes/gen"), "{line}");
    // the renamed package round-trips: the value read back is the name the generated crate
    // declares
    assert_eq!(
        parsed["dependencies"]["types"]["package"].as_str(),
        Some("ty\u{301}pes"),
        "{line}"
    );
}

#[test]
fn the_sanitizer_strips_a_verbatim_prefix_and_maps_separators() {
    // `Path::display` is the identity on every OS, so this literal is meaningful everywhere
    assert_eq!(
        crate::cargo_toml::dependency_management::sanitize_path_for_toml(Path::new(r"\\?\C:\a\b")),
        "C:/a/b"
    );
}

#[test]
fn a_sibling_directory_with_a_character_debug_escapes_links_by_a_valid_toml_path_alone() {
    // the generated crate is named as the key, so only the `path` value carries the combining
    // accent
    let tmp = tempfile::tempdir().unwrap();
    let dir = "ty\u{301}pes";
    sibling(tmp.path(), dir);
    generated_crate(tmp.path(), dir, "types");
    let sib = Sibling {
        key: "types".into(),
        dir: std::fs::canonicalize(tmp.path().join(dir)).unwrap(),
    };
    let line = sibling_table(&sib).unwrap();
    let parsed: toml::Value = line
        .parse()
        .unwrap_or_else(|e| panic!("not valid TOML ({e}): {line}"));
    assert!(
        parsed["dependencies"]["types"].get("package").is_none(),
        "{line}"
    );
    assert!(
        parsed["dependencies"]["types"]["path"]
            .as_str()
            .unwrap()
            .ends_with("ty\u{301}pes/gen"),
        "{line}"
    );
}

#[test]
fn a_manifest_naming_the_hyphenated_sibling_gets_the_host_link_from_the_generated_manifest() {
    let tmp = tempfile::tempdir().unwrap();
    sibling(tmp.path(), "key-types");
    let app = app_with(
        tmp.path(),
        &["key-types"],
        &format!("use key_types::Key;\n{}", NEXT_ID_VIA.replace("KEY", "Key")),
    );
    write(
        &app.join("Cargo.toml"),
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[dependencies]\n\
            key-types = { path = \"../key-types/gen\" }\n",
    );
    // the package's own line names the hyphenated key; the host writes the underscore crate
    // name from the generated manifest
    let halves = collect(&app, &unbridged);
    assert_eq!(halves.crates.len(), 1, "{:?}", halves.unserved);
    assert_eq!(
        halves.crates[0].siblings.len(),
        1,
        "{:?}",
        halves.crates[0].siblings
    );
    let cargo = host_cargo_toml(&app);
    let deps = host_deps(&cargo, |k| k == "key_types" || k == "key-types");
    assert_eq!(
        deps.len(),
        1,
        "one link, from the generated manifest: {cargo}"
    );
    assert_eq!(
        deps[0]["path"].as_str(),
        Some(gen_path(tmp.path(), "key-types").as_str()),
        "{cargo}"
    );
    assert!(
        !cargo.contains("../key-types/gen"),
        "the Cargo.toml line is not copied: {cargo}"
    );
}

#[test]
fn a_manifest_naming_sibling_in_a_target_table_gets_the_host_link_from_the_generated_manifest() {
    let tmp = tempfile::tempdir().unwrap();
    sibling(tmp.path(), "types");
    let app = app_with(
        tmp.path(),
        &["types"],
        &format!("use types::Key;\n{}", NEXT_ID_VIA.replace("KEY", "Key")),
    );
    write(
        &app.join("Cargo.toml"),
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n\
            [target.'cfg(any(unix, windows))'.dependencies]\ntypes = { path = \"../types/gen\" \
            }\n",
    );
    // a target table is read the same way
    let halves = collect(&app, &unbridged);
    assert_eq!(halves.crates.len(), 1, "{:?}", halves.unserved);
    assert_eq!(
        halves.crates[0].siblings.len(),
        1,
        "{:?}",
        halves.crates[0].siblings
    );
    let cargo = host_cargo_toml(&app);
    let deps = host_deps(&cargo, |k| k.starts_with("types"));
    assert_eq!(
        deps.len(),
        1,
        "one link, from the generated manifest: {cargo}"
    );
    assert_eq!(
        deps[0]["path"].as_str(),
        Some(gen_path(tmp.path(), "types").as_str()),
        "{cargo}"
    );
    assert!(
        !cargo.contains("../types/gen"),
        "the Cargo.toml line is not copied: {cargo}"
    );
}

#[test]
fn a_graph_that_does_not_resolve_is_the_error_not_a_false_wj0221_nor_a_root_only_run() {
    // `app` declares a path dependency whose wj.toml is not valid TOML: it classifies as a
    // Windjammer package and fails to parse, offline and every time, so the package
    // graph is an error
    let tmp = tempfile::tempdir().unwrap();
    write(&tmp.path().join("bad/wj.toml"), "[package\nname = = \n");
    let app = app_with(
        tmp.path(),
        &["bad"],
        "#[no_mangle]\npub extern \"C\" fn next_id(id: u32) -> u32 {\n    id + 1\n}\n",
    );
    let halves = collect(&app, &unbridged);
    assert!(halves.crates.is_empty(), "nothing is served half-way");
    let all = halves.problems.join("\n");
    assert!(
        all.contains("does not resolve") && !all.contains("WJ0221"),
        "{all}"
    );
    // the same error `wj check` and `wj build` give
    let check = crate::package::cargo_edges::check(&app).expect_err("check stops too");
    assert_eq!(all, check);
}

/// `root` -> `mid` (a hybrid git dependency whose Rust half names `leaf::Key`) -> `leaf` (a git
/// dependency of `mid`). The bare repositories are seeded in `root/.wj-cache/git` under
/// `https://example.invalid/*.git`, so resolving needs no network and a
/// resolution that used another cache root would have to fetch.
#[test]
fn the_siblings_of_a_git_dependency_come_from_the_project_graph_and_nothing_is_written_into_it() {
    use crate::package::graph::{cache_key, git_cache_dir};
    let git = |dir: &Path, args: &[&str]| -> String {
        let o = crate::git::new()
            .current_dir(dir)
            .args([
                "-c",
                "user.email=t@t",
                "-c",
                "user.name=t",
                "-c",
                "commit.gpgsign=false",
                "-c",
                "core.hooksPath=",
            ])
            .args(args)
            .output()
            .unwrap_or_else(|e| panic!("git must be installed to run this test: {e}"));
        assert!(
            o.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        String::from_utf8_lossy(&o.stdout).trim().to_string()
    };
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root");
    let (leaf_url, mid_url) = (
        "https://example.invalid/leaf.git",
        "https://example.invalid/mid.git",
    );
    let commit = |name: &str, files: &[(&str, String)]| -> String {
        let d = tmp.path().join(format!("src-{name}"));
        for (p, b) in files {
            write(&d.join(p), b);
        }
        git(&d, &["init", "-q"]);
        git(&d, &["add", "."]);
        git(&d, &["commit", "-q", "-m", "x"]);
        git(&d, &["rev-parse", "HEAD"])
    };
    let leaf_rev = commit(
        "leaf",
        &[
            (
                "wj.toml",
                "[package]\nname = \"leaf\"\nversion = \"0.1.0\"\n".into(),
            ),
            (
                "src/lib.wj",
                "pub struct Key {\n    pub id: u32,\n}\n".into(),
            ),
        ],
    );
    let mid_rev = commit(
        "mid",
        &[
            (
                "wj.toml",
                format!(
                    "[package]\nname = \"mid\"\nversion = \"0.1.0\"\n\n\
                [dependencies]\nleaf = {{ git = \"{leaf_url}\", rev = \"{leaf_rev}\" }}\n"
                ),
            ),
            (
                "Cargo.toml",
                "[package]\nname = \"mid\"\nversion = \"0.1.0\"\nedition = \
                \"2021\"\n"
                    .into(),
            ),
            ("src/lib.rs", "mod ffi;\n".into()),
            ("src/ffi/mod.rs", "pub mod store;\n".into()),
            (
                "src/ffi/store.rs",
                format!(
                    "use leaf::Key;\n\
                {}",
                    NEXT_ID_VIA.replace("KEY", "Key")
                ),
            ),
            (
                "src/store.wj",
                "extern fn next_id(id: u32) -> u32\n\npub fn bump(id: u32) -> u32 \
                {\n    next_id(id)\n}\n"
                    .into(),
            ),
        ],
    );
    let cache = git_cache_dir(&root);
    std::fs::create_dir_all(&cache).unwrap();
    for (name, url) in [("leaf", leaf_url), ("mid", mid_url)] {
        let bare = cache.join(format!("{}.git", cache_key(url).unwrap()));
        let bare_s = bare.to_string_lossy().to_string();
        git(
            tmp.path(),
            &[
                "clone",
                "-q",
                "--bare",
                "--template=",
                &tmp.path().join(format!("src-{name}")).to_string_lossy(),
                &bare_s,
            ],
        );
        git(
            tmp.path(),
            &["--git-dir", &bare_s, "config", "remote.origin.url", url],
        );
    }
    write(
        &root.join("wj.toml"),
        &format!(
            "[package]\nname = \"root\"\nversion = \"0.1.0\"\n\n[dependencies]\nmid = {{ \
            git = \"{mid_url}\", rev = \"{mid_rev}\" }}\n"
        ),
    );
    write(&root.join("src/main.wj"), "fn main() {}\n");
    // the siblings' gen crates are not built here: the names are read at write time, not at
    // collect time
    let halves = collect(&root, &unbridged);
    assert_eq!(halves.crates.len(), 1, "{:?}", halves.unserved);
    let keys: Vec<&str> = halves.crates[0]
        .siblings
        .iter()
        .map(|s| s.key.as_str())
        .collect();
    assert_eq!(keys, vec!["leaf"], "{:?}", halves.unserved);
    let mid = halves
        .steps
        .iter()
        .find(|st| st.node.name == "mid")
        .unwrap_or_else(|| panic!("no step for mid"));
    assert!(!mid.dir.join(".wj-cache").exists(), "{}", mid.dir.display());
    assert!(!mid.dir.join("wj.lock").exists(), "{}", mid.dir.display());
}

#[test]
fn a_sibling_named_only_in_the_tokens_of_a_macro_is_linked() {
    let tmp = tempfile::tempdir().unwrap();
    sibling(tmp.path(), "types");
    let app = app_with(
        tmp.path(),
        &["types"],
        "macro_rules! wrap {\n    ($e:expr) => {\n        $e\n    };\n}\n\n#[no_mangle]\npub \
            extern \"C\" fn next_id(id: u32) -> u32 {\n    let k = wrap!(types::Key { id \
            });\n    k.id + 1\n}\n",
    );
    let halves = collect(&app, &unbridged);
    assert_eq!(halves.crates.len(), 1, "{:?}", halves.unserved);
    let keys: Vec<&str> = halves.crates[0]
        .siblings
        .iter()
        .map(|s| s.key.as_str())
        .collect();
    assert_eq!(keys, vec!["types"], "{:?}", halves.unserved);
}

#[test]
fn a_local_module_named_like_a_dependency_links_no_sibling() {
    // `ffi/store.rs` declares its own `mod types` and uses `types::Key`: that is the module,
    // not the sibling `types`
    let tmp = tempfile::tempdir().unwrap();
    sibling(tmp.path(), "types");
    let app = app_with(
        tmp.path(),
        &["types"],
        "pub mod types {\n    pub struct Key {\n        pub id: u32,\n    }\n}\n\n\
            #[no_mangle]\npub extern \"C\" fn next_id(id: u32) -> u32 {\n    let k = \
            types::Key { id };\n    k.id + 1\n}\n",
    );
    let halves = collect(&app, &unbridged);
    assert_eq!(halves.crates.len(), 1, "{:?}", halves.unserved);
    assert!(
        halves.crates[0].siblings.is_empty(),
        "{:?}",
        halves.crates[0].siblings
    );
}

#[test]
fn an_absolute_path_names_the_sibling_even_beside_a_local_module_of_the_same_name() {
    let tmp = tempfile::tempdir().unwrap();
    sibling(tmp.path(), "types");
    let app = app_with(
        tmp.path(),
        &["types"],
        "pub mod types {\n    pub struct Key {\n        pub id: u32,\n    }\n}\n\n\
            #[no_mangle]\npub extern \"C\" fn next_id(id: u32) -> u32 {\n    let k = \
            ::types::Key { id };\n    k.id + 1\n}\n",
    );
    let halves = collect(&app, &unbridged);
    assert_eq!(halves.crates.len(), 1, "{:?}", halves.unserved);
    let keys: Vec<&str> = halves.crates[0]
        .siblings
        .iter()
        .map(|s| s.key.as_str())
        .collect();
    assert_eq!(keys, vec!["types"], "{:?}", halves.unserved);
}

#[test]
fn a_use_with_a_leading_colon_names_the_sibling_beside_a_local_module() {
    let tmp = tempfile::tempdir().unwrap();
    sibling(tmp.path(), "types");
    let app = app_with(
        tmp.path(),
        &["types"],
        "pub mod types {\n    pub struct Key {\n        pub id: u32,\n    }\n}\n\nuse \
            ::types::Key as Other;\n\n#[no_mangle]\npub extern \"C\" fn next_id(id: u32) -> \
            u32 {\n    let k = Other { id };\n    k.id + 1\n}\n",
    );
    let halves = collect(&app, &unbridged);
    let keys: Vec<&str> = halves.crates[0]
        .siblings
        .iter()
        .map(|s| s.key.as_str())
        .collect();
    assert_eq!(keys, vec!["types"], "{:?}", halves.unserved);
}

#[test]
fn a_sibling_named_only_in_test_code_is_not_linked() {
    let tmp = tempfile::tempdir().unwrap();
    sibling(tmp.path(), "types");
    let app = app_with(
        tmp.path(),
        &["types"],
        "#[no_mangle]\npub extern \"C\" fn next_id(id: u32) -> u32 {\n    id + 1\n}\n\n\
            #[cfg(test)]\nmod tests {\n    use types::Key;\n\n    #[test]\n    fn key() \
                {\n        let _ = Key { id: 1 };\n    }\n}\n",
    );
    let halves = collect(&app, &unbridged);
    assert_eq!(halves.crates.len(), 1, "{:?}", halves.unserved);
    assert!(
        halves.crates[0].siblings.is_empty(),
        "{:?}",
        halves.crates[0].siblings
    );
}

#[test]
fn the_path_roots_of_a_file_follow_macro_tokens_and_skip_test_items() {
    let tmp = tempfile::tempdir().unwrap();
    let f = tmp.path().join("x.rs");
    write(
        &f,
        "fn f() {\n    m!(a::B, vec![c::D::new()]);\n}\n\n#[cfg(test)]\nfn t() {\n    e::F;\n\
            }\n\n#[cfg(test)]\nmod tests {\n    use g::H;\n}\n",
    );
    let roots: Vec<String> = crate::package::own_rust::rust_path_roots(&f)
        .into_iter()
        .collect();
    assert_eq!(roots, vec!["a".to_string(), "c".to_string()]);
}

#[test]
fn a_mid_package_of_the_project_graph_links_its_own_sibling_without_writing_into_it() {
    // `root` -> `mid` (hybrid, its Rust half names `leaf::Key`) -> `leaf`: the siblings of
    // `mid` come from the project's package graph
    let tmp = tempfile::tempdir().unwrap();
    sibling(tmp.path(), "leaf");
    let mid = app_with(
        tmp.path(),
        &["leaf"],
        &format!("use leaf::Key;\n{}", NEXT_ID_VIA.replace("KEY", "Key")),
    );
    std::fs::rename(&mid, tmp.path().join("mid")).unwrap();
    write(
        &tmp.path().join("root/wj.toml"),
        "[package]\nname = \"root\"\nversion = \"0.1.0\"\n\n[dependencies]\nmid = { path = \
            \"../mid\" }\n",
    );
    write(&tmp.path().join("root/src/main.wj"), "fn main() {}\n");
    let halves = collect(&tmp.path().join("root"), &unbridged);
    assert_eq!(halves.crates.len(), 1, "{:?}", halves.unserved);
    let keys: Vec<&str> = halves.crates[0]
        .siblings
        .iter()
        .map(|s| s.key.as_str())
        .collect();
    assert_eq!(keys, vec!["leaf"], "{:?}", halves.unserved);
}

#[test]
fn a_manifest_naming_sibling_under_a_build_path_gets_the_host_link_from_the_generated_manifest() {
    let tmp = tempfile::tempdir().unwrap();
    sibling(tmp.path(), "types");
    let app = app_with(
        tmp.path(),
        &["types"],
        &format!("use types::Key;\n{}", NEXT_ID_VIA.replace("KEY", "Key")),
    );
    write(
        &tmp.path().join("types/build/Cargo.toml"),
        "[package]\nname = \"types\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    write(
        &app.join("Cargo.toml"),
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[dependencies]\n\
            types= { path = \"../types/build\" }\n",
    );
    // `../types/build` is the same package as `../types/gen`
    let halves = collect(&app, &unbridged);
    assert_eq!(halves.crates.len(), 1, "{:?}", halves.unserved);
    assert_eq!(
        halves.crates[0].siblings.len(),
        1,
        "{:?}",
        halves.crates[0].siblings
    );
    let cargo = host_cargo_toml(&app);
    let deps = host_deps(&cargo, |k| k.starts_with("types"));
    assert_eq!(
        deps.len(),
        1,
        "one link, from the generated manifest: {cargo}"
    );
    assert_eq!(
        deps[0]["path"].as_str(),
        Some(gen_path(tmp.path(), "types").as_str()),
        "{cargo}"
    );
    assert!(
        !cargo.contains("../types/build"),
        "the Cargo.toml line is not copied: {cargo}"
    );
}

#[test]
fn a_hyphenated_sibling_is_linked_under_the_name_its_generated_crate_declares() {
    let tmp = tempfile::tempdir().unwrap();
    sibling(tmp.path(), "key-types");
    generated_crate(tmp.path(), "key-types", "key_types");
    let app = app_with(
        tmp.path(),
        &["key-types"],
        &format!("use key_types::Key;\n{}", NEXT_ID_VIA.replace("KEY", "Key")),
    );
    let cargo = host_cargo_toml(&app);
    let dep = host_dep(&cargo, "key_types").unwrap_or_else(|| panic!("{cargo}"));
    // the key is the crate the Rust names; the package is what the generated Cargo.toml calls
    // itself
    assert_ne!(
        dep.get("package").and_then(|p| p.as_str()),
        Some("key-types"),
        "{cargo}"
    );
    assert_eq!(
        dep["path"].as_str(),
        Some(gen_path(tmp.path(), "key-types").as_str()),
        "{cargo}"
    );
}

#[test]
fn a_sibling_whose_generated_crate_has_another_name_is_linked_as_that_package() {
    let tmp = tempfile::tempdir().unwrap();
    sibling(tmp.path(), "types");
    // a `[project].name` wins over the package name in the compiled build
    generated_crate(tmp.path(), "types", "renamed_types");
    let app = app_with(
        tmp.path(),
        &["types"],
        &format!("use types::Key;\n{}", NEXT_ID_VIA.replace("KEY", "Key")),
    );
    let cargo = host_cargo_toml(&app);
    let dep = host_dep(&cargo, "types").unwrap_or_else(|| panic!("{cargo}"));
    assert_eq!(dep["package"].as_str(), Some("renamed_types"), "{cargo}");
}

/// `app` -> `types` -> `base`: the Rust half of `app` names `types::Key`; `base` is `types`'s
/// own dependency.
fn app_over_types_over_base(root: &Path) -> PathBuf {
    sibling(root, "base");
    sibling(root, "types");
    write(
        &root.join("types/wj.toml"),
        "[package]\nname = \"types\"\nversion = \"0.1.0\"\n\n[dependencies]\nbase = { path = \
            \"../base\" }\n",
    );
    app_with(
        root,
        &["types"],
        &format!("use types::Key;\n{}", NEXT_ID_VIA.replace("KEY", "Key")),
    )
}

#[test]
fn changing_a_transitive_siblings_source_changes_the_host_key() {
    let tmp = tempfile::tempdir().unwrap();
    let app = app_over_types_over_base(tmp.path());
    let before = collect(&app, &unbridged).key_text();
    write(
        &tmp.path().join("base/src/lib.wj"),
        "pub struct Key {\n    pub id: u32,\n    pub extra: u32,\n}\n",
    );
    assert_ne!(before, collect(&app, &unbridged).key_text());
}

#[test]
fn building_the_siblings_of_a_dependency_writes_nothing_into_that_dependency() {
    // `app` -> `mid` (hybrid, its Rust half names `leaf::Key`) -> `leaf`
    let tmp = tempfile::tempdir().unwrap();
    sibling(tmp.path(), "leaf");
    let mid = app_with(
        tmp.path(),
        &["leaf"],
        &format!("use leaf::Key;\n{}", NEXT_ID_VIA.replace("KEY", "Key")),
    );
    let mid = std::fs::rename(&mid, tmp.path().join("mid"))
        .map(|_| tmp.path().join("mid"))
        .unwrap();
    write(
        &tmp.path().join("root/wj.toml"),
        "[package]\nname = \"root\"\nversion = \"0.1.0\"\n\n[dependencies]\nmid = { path = \
            \"../mid\" }\n",
    );
    write(&tmp.path().join("root/src/main.wj"), "fn main() {}\n");
    let halves = collect(&tmp.path().join("root"), &unbridged);
    assert_eq!(halves.crates.len(), 1, "{:?}", halves.unserved);
    assert!(!mid.join(".wj-cache").exists() && !mid.join("wj.lock").exists());
}

#[test]
fn a_sibling_that_is_not_a_step_of_the_projects_graph_is_an_error() {
    let tmp = tempfile::tempdir().unwrap();
    sibling(tmp.path(), "stray");
    write(
        &tmp.path().join("app/wj.toml"),
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\n",
    );
    let halves = PkgHalves {
        crates: vec![PkgCrate {
            dir_name: "wj_pkg_app".into(),
            cargo_toml: String::new(),
            lib_rs: String::new(),
            inputs: Vec::new(),
            siblings: vec![Sibling {
                key: "stray".into(),
                dir: tmp.path().join("stray"),
            }],
            pkg_dir: tmp.path().join("app"),
            hosted: Vec::new(),
        }],
        ..Default::default()
    };
    let e = halves
        .build_siblings(Output::default(), &mut |_| {})
        .unwrap_err();
    assert!(e.contains("stray"), "{e}");
}

#[test]
fn the_host_key_follows_the_compiler_that_generates_the_siblings() {
    let tmp = tempfile::tempdir().unwrap();
    let app = app_over_types_over_base(tmp.path());
    let halves = collect(&app, &unbridged);
    assert_ne!(
        halves.key_text_with("compiler-a"),
        halves.key_text_with("compiler-b")
    );
    assert_eq!(
        halves.key_text_with("compiler-a"),
        halves.key_text_with("compiler-a")
    );
}

#[test]
fn a_package_without_siblings_has_a_key_that_ignores_the_compiler() {
    let tmp = tempfile::tempdir().unwrap();
    let app = app_with(
        tmp.path(),
        &[],
        "#[no_mangle]\npub extern \"C\" fn next_id(id: u32) -> u32 {\n    id + 1\n}\n",
    );
    let halves = collect(&app, &unbridged);
    assert_eq!(halves.crates.len(), 1, "{:?}", halves.unserved);
    assert_eq!(
        halves.key_text_with("compiler-a"),
        halves.key_text_with("compiler-b")
    );
}

/// The host crate of the package at `/p/<name>` with `cargo_toml` as its manifest so far, naming
/// `hosted` (key, package dir) siblings.
fn host_crate(name: &str, cargo_toml: &str, hosted: &[(&str, &str)]) -> PkgCrate {
    PkgCrate {
        dir_name: format!("wj_pkg_{name}"),
        cargo_toml: cargo_toml.into(),
        lib_rs: String::new(),
        inputs: Vec::new(),
        siblings: Vec::new(),
        pkg_dir: PathBuf::from(format!("/p/{name}")),
        hosted: hosted
            .iter()
            .map(|(key, d)| Sibling {
                key: (*key).into(),
                dir: PathBuf::from(d),
            })
            .collect(),
    }
}

/// The manifest so far of a package crate with a `libc` dependency and then `tail`.
fn manifest_ending_in(name: &str, tail: &str) -> String {
    format!(
        "[package]\nname = \"wj_pkg_{name}\"\nversion = \"0.0.0\"\nedition = \"2021\"\n\
        publish = false\n\n[lib]\npath = \"lib.rs\"\n\n[dependencies]\nlibc = \"0.2\"\n{tail}"
    )
}

/// The `Cargo.toml` that `write` wrote for `crate_dir` under `host`, parsed.
fn written_manifest(host: &Path, crate_dir: &str) -> toml::Value {
    std::fs::read_to_string(host.join("pkgs").join(crate_dir).join("Cargo.toml"))
        .unwrap()
        .parse()
        .unwrap()
}

#[test]
fn a_hosted_sibling_is_a_dependency_of_a_crate_whose_manifest_ends_in_features() {
    let tmp = tempfile::tempdir().unwrap();
    let mut out = PkgHalves {
        crates: vec![
            host_crate(
                "app",
                &manifest_ending_in("app", "\n[features]\nfast = []\n"),
                &[("sib", "/p/sib")],
            ),
            host_crate("sib", &manifest_ending_in("sib", ""), &[]),
        ],
        ..Default::default()
    };
    link_hosted(&mut out);
    assert!(out.problems.is_empty(), "{:?}", out.problems);
    out.write(tmp.path()).unwrap();
    let m = written_manifest(tmp.path(), "wj_pkg_app");
    let sib = &m["dependencies"]["sib"];
    assert_eq!(sib["package"].as_str(), Some("wj_pkg_sib"), "{m}");
    assert_eq!(sib["path"].as_str(), Some("../wj_pkg_sib"), "{m}");
    assert!(m["dependencies"].get("libc").is_some(), "{m}");
    assert_eq!(
        m["features"].as_table().unwrap().keys().collect::<Vec<_>>(),
        ["fast"],
        "{m}"
    );
}

#[test]
fn a_gen_sibling_is_a_dependency_of_a_crate_whose_manifest_ends_in_a_target_table() {
    let tmp = tempfile::tempdir().unwrap();
    sibling(tmp.path(), "types");
    let dir = std::fs::canonicalize(tmp.path().join("types")).unwrap();
    let mut app = host_crate(
        "app",
        &manifest_ending_in(
            "app",
            "\n[target.\"cfg(unix)\".dependencies]\nnix = \"0.29\"\n",
        ),
        &[],
    );
    app.siblings = vec![Sibling {
        key: "types".into(),
        dir,
    }];
    let halves = PkgHalves {
        crates: vec![app],
        ..Default::default()
    };
    halves.write(&tmp.path().join("host")).unwrap();
    let m = written_manifest(&tmp.path().join("host"), "wj_pkg_app");
    let types = &m["dependencies"]["types"];
    assert!(
        types["path"]
            .as_str()
            .is_some_and(|p| p.ends_with("types/gen")),
        "{m}"
    );
    let unix = &m["target"]["cfg(unix)"]["dependencies"];
    assert_eq!(
        unix.as_table().unwrap().keys().collect::<Vec<_>>(),
        ["nix"],
        "{m}"
    );
}

#[test]
fn a_cargo_dependency_sharing_a_hosted_siblings_key_is_an_error_not_a_second_entry() {
    let mut out = PkgHalves {
        crates: vec![
            host_crate(
                "app",
                &manifest_ending_in("app", "sib = \"1\"\n"),
                &[("sib", "/p/sib")],
            ),
            host_crate("sib", &manifest_ending_in("sib", ""), &[]),
        ],
        ..Default::default()
    };
    link_hosted(&mut out);
    assert_eq!(out.problems.len(), 1, "{:?}", out.problems);
    let p = &out.problems[0];
    assert!(
        p.contains("wj_pkg_app") && p.contains("`sib`") && p.contains("share a key"),
        "{p}"
    );
    assert_eq!(out.crates[0].cargo_toml.matches("sib =").count(), 1);
}

#[test]
fn a_cargo_dependency_sharing_a_gen_siblings_key_is_an_error_not_a_second_entry() {
    let tmp = tempfile::tempdir().unwrap();
    sibling(tmp.path(), "types");
    let mut app = host_crate("app", &manifest_ending_in("app", "types = \"1\"\n"), &[]);
    app.siblings = vec![Sibling {
        key: "types".into(),
        dir: std::fs::canonicalize(tmp.path().join("types")).unwrap(),
    }];
    let halves = PkgHalves {
        crates: vec![app],
        ..Default::default()
    };
    let e = halves.write(&tmp.path().join("host")).unwrap_err();
    assert!(
        e.contains("wj_pkg_app") && e.contains("`types`") && e.contains("share a key"),
        "{e}"
    );
}

/// A hybrid package `name` under `root`: its wj.toml declares the path dependencies `wj_deps`,
/// its Cargo.toml `[dependencies]` holds `cargo_deps`, and its Rust half serves
/// `<name>_next_id` with `rs` before it.
fn hybrid(root: &Path, name: &str, wj_deps: &[&str], cargo_deps: &str, rs: &str) -> PathBuf {
    let dir = root.join(name);
    let declared: String = wj_deps
        .iter()
        .map(|d| format!("{d} = {{ path = \"../{d}\" }}\n"))
        .collect();
    write(
        &dir.join("wj.toml"),
        &format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\n\n[dependencies]\n{declared}"),
    );
    write(
        &dir.join("Cargo.toml"),
        &format!(
            "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n\
            [dependencies]\n{cargo_deps}"
        ),
    );
    write(&dir.join("src/lib.rs"), "pub mod ffi;\n");
    write(&dir.join("src/ffi/mod.rs"), "pub mod store;\n");
    write(
        &dir.join("src/ffi/store.rs"),
        &format!(
            "{rs}pub struct Key {{\n    pub id: u32,\n}}\n\n#[no_mangle]\npub extern \"C\" fn \
            {name}_next_id(id: u32) -> u32 {{\n    id + 1\n}}\n"
        ),
    );
    write(
        &dir.join("src/store.wj"),
        &format!(
            "extern fn {name}_next_id(id: u32) -> u32\n\npub fn bump(id: u32) -> u32 {{\n    \
            {name}_next_id(id)\n}}\n"
        ),
    );
    dir
}

#[test]
fn hosted_packages_that_depend_on_each_other_are_a_dependency_cycle_naming_a_package() {
    let tmp = tempfile::tempdir().unwrap();
    hybrid(
        tmp.path(),
        "sib",
        &["app"],
        "",
        "pub use app::ffi::store::Key as AppKey;\n",
    );
    let app = hybrid(
        tmp.path(),
        "app",
        &["sib"],
        "",
        "pub use sib::ffi::store::Key as SibKey;\n",
    );
    let halves = collect(&app, &unbridged);
    let found = halves.problems.join("\n");
    // the chain names each package, not a path that walks through them
    assert!(
        found.contains("dependency cycle") && found.contains("`app` -> `sib` -> `app`"),
        "{found}"
    );
    assert!(halves.crates.is_empty(), "nothing is served from a cycle");
}

#[test]
fn a_cargo_dependency_sharing_the_key_of_a_hosted_sibling_the_rust_names_is_a_load_problem() {
    let tmp = tempfile::tempdir().unwrap();
    hybrid(tmp.path(), "sib", &[], "", "");
    let app = hybrid(
        tmp.path(),
        "app",
        &["sib"],
        "sib = \"1\"\n",
        "pub use sib::ffi::store::Key as SibKey;\n",
    );
    let halves = collect(&app, &unbridged);
    let found = halves.problems.join("\n");
    assert!(
        found.contains("`sib`") && found.contains("share a key"),
        "{found}"
    );
}

#[test]
fn a_key_toml_must_quote_is_one_quoted_dependency_table() {
    // a key with a dot (or a quote) is not a bare TOML key: unquoted, `my.sib` would be the table
    // `sib` inside a table `my`
    assert_eq!(dependency_header("my.sib"), "[dependencies.\"my.sib\"]\n");
    assert_eq!(dependency_header("my_sib-2"), "[dependencies.my_sib-2]\n");
    let tmp = tempfile::tempdir().unwrap();
    sibling(tmp.path(), "sib");
    for key in ["my.sib", "my\"sib"] {
        let sib = Sibling {
            key: key.into(),
            dir: std::fs::canonicalize(tmp.path().join("sib")).unwrap(),
        };
        let mut manifest = "[package]\nname = \"app\"\n".to_string();
        add_dependency(&mut manifest, key, &sibling_table(&sib).unwrap()).unwrap();
        let parsed: toml::Value = manifest
            .parse()
            .unwrap_or_else(|e| panic!("not valid TOML ({e}): {manifest}"));
        let deps = parsed["dependencies"].as_table().unwrap();
        assert_eq!(deps.keys().collect::<Vec<_>>(), [key], "{manifest}");
        assert_eq!(deps[key]["package"].as_str(), Some("sib"), "{manifest}");
        assert!(
            deps[key]["path"].as_str().unwrap().ends_with("sib/gen"),
            "{manifest}"
        );
        // the key is taken, so a second link under it is the collision error, not a second entry
        assert!(
            add_dependency(&mut manifest, key, "").is_err(),
            "{manifest}"
        );
    }
}
