use super::*;
use crate::package::own_rust::names_module;

#[test]
fn a_module_is_named_by_a_whole_path_segment() {
    let t = vec!["use crate::trace_ffi::frame_count\n".to_string()];
    assert!(names_module(&t, "trace_ffi"));
    assert!(!names_module(&t, "trace"));
    assert!(!names_module(
        &["use mycrate::trace_ffi::x".to_string()],
        "trace_ffi"
    ));
}

#[test]
fn inline_toml_keeps_tables_and_arrays() {
    let v: toml::Value = "x = { path = \"/a\", features = [\"web\"], default-features = false }"
        .parse()
        .unwrap();
    let s = inline(v.get("x").unwrap());
    assert!(
        s.contains("path = \"/a\"")
            && s.contains("features = [\"web\"]")
            && s.contains("default-features = false"),
        "{s}"
    );
}

fn write(path: &Path, body: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, body).unwrap();
}

/// A run without a host bridge (`wj test`, the REPL).
fn unbridged(_: &str) -> bool {
    false
}

fn parsed(src: &str) -> Vec<syn::File> {
    vec![syn::parse_file(src).unwrap()]
}

#[test]
fn an_extern_is_served_by_the_package_whose_ffi_defines_it() {
    let ffi =
        parsed("#[no_mangle]\npub extern \"C\" fn wal_delete_ffi(p: FfiString) -> bool { true }\n");
    assert!(extern_defs(&ffi).contains("wal_delete_ffi"));
    assert!(!extern_defs(&ffi).contains("wal_delete"));
    assert!(!extern_defs(&ffi).contains("other_ffi"));
}

#[test]
fn an_extern_is_defined_by_an_item_not_by_text() {
    // a comment, a string, a foreign declaration, a non-C function and a generic spelling the
    // old text search got wrong
    let decoys = parsed(
        "// pub extern \"C\" fn hidden_ffi(x: i64) -> i64 {}\n/* extern \"C\" \
        fn hidden_ffi( */\nconst S: &str = \"extern \\\"C\\\" fn hidden_ffi(\";\nextern \"C\" \
        { pub fn hidden_ffi(x: i64) -> i64; }\nfn hidden_ffi(x: i64) -> i64 { x }\n",
    );
    assert!(!extern_defs(&decoys).contains("hidden_ffi"));
    let spaced = parsed(
        "pub extern \"C\" fn   shown_ffi <T: Copy> (x: T) -> T { x }\nmod \
        inner { #[no_mangle] pub extern \"C\" fn nested_ffi() {} }\n",
    );
    assert!(
        extern_defs(&spaced).contains("shown_ffi") && extern_defs(&spaced).contains("nested_ffi")
    );
}

/// `sib` (its `ffi` defines `sib_twice_ffi`) and `app` (its `ffi` defines `app_quad_ffi`);
/// `app`'s wj.toml declares `sib`.
fn app_and_sibling(root: &Path) -> PathBuf {
    let sib = root.join("sib");
    write(
        &sib.join("wj.toml"),
        "[package]\nname = \"sib\"\nversion = \"0.1.0\"\n\n[lib]\n",
    );
    write(
        &sib.join("Cargo.toml"),
        "[package]\nname = \"sib\"\nversion = \"0.1.0\"\nedition = \
        \"2021\"\n\n[lib]\npath = \"lib.rs\"\n",
    );
    write(&sib.join("lib.rs"), "mod ffi;\n");
    write(&sib.join("ffi/mod.rs"), "pub mod helper;\n");
    write(
        &sib.join("ffi/helper.rs"),
        "#[no_mangle]\npub extern \"C\" fn sib_twice_ffi(x: i64) -> i64 {\n    x * 2\n}\n",
    );
    write(&sib.join("src/mod.wj"), "pub mod twice\n");
    write(
        &sib.join("src/twice.wj"),
        "extern fn sib_twice_ffi(x: i64) -> i64\n\npub fn \
        twice(x: i64) -> i64 {\n    sib_twice_ffi(x)\n}\n",
    );
    let app = root.join("app");
    write(
        &app.join("wj.toml"),
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n[lib]\n\n\
        [dependencies]\nsib = { path = \"../sib\" }\n",
    );
    write(
        &app.join("Cargo.toml"),
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \
        \"2021\"\n\n[lib]\npath = \"lib.rs\"\n",
    );
    write(&app.join("lib.rs"), "mod ffi;\n");
    write(&app.join("ffi/mod.rs"), "pub mod quad;\n");
    write(
        &app.join("ffi/quad.rs"),
        "#[no_mangle]\npub extern \"C\" fn app_quad_ffi(x: i64) -> i64 {\n    x * 4\n}\n",
    );
    write(&app.join("src/mod.wj"), "pub mod quad\n");
    write(
        &app.join("src/quad.wj"),
        "extern fn app_quad_ffi(x: i64) -> i64\n\npub fn quad(x: \
        i64) -> i64 {\n    app_quad_ffi(x)\n}\n",
    );
    app
}

/// Rust in `ffi/` that does not parse stops the load and names the file.
#[test]
fn an_ffi_file_that_does_not_parse_stops_the_load_naming_it() {
    let tmp = tempfile::TempDir::new().unwrap();
    let app = app_and_sibling(tmp.path());
    write(&app.join("ffi/x.rs"), "pub fn broken( {\n");
    let halves = collect(&app, &unbridged);
    let all = halves.problems.join("\n");
    assert!(
        all.contains("x.rs") && all.contains("does not parse as Rust"),
        "{all}"
    );
}

/// An extern nothing serves is a W0021 warning naming the symbol and the declaring file, never
/// a load error.
#[test]
fn an_extern_nothing_defines_warns_w0021_and_the_load_goes_on() {
    let tmp = tempfile::TempDir::new().unwrap();
    let app = app_and_sibling(tmp.path());
    write(
        &app.join("src/quad.wj"),
        "extern fn app_quad_fff(x: i64) -> i64\nextern fn \
        app_quad_ffi(x: i64) -> i64\n\npub fn quad(x: i64) -> i64 {\n    app_quad_ffi(x)\n}\n",
    );
    let halves = collect(&app, &unbridged);
    assert!(halves.problems.is_empty(), "{:?}", halves.problems);
    assert_eq!(halves.crates.len(), 2, "both Rust halves are still served");
    let all = halves.unserved.join("\n");
    assert!(
        all.contains("W0021")
            && all.contains("app_quad_fff")
            && all.contains("quad.wj")
            && !all.contains("`app_quad_ffi`"),
        "{all}"
    );
    // the control: a symbol a sibling defines is not reported
    write(
        &app.join("src/quad.wj"),
        "extern fn sib_twice_ffi(x: i64) -> i64\nextern fn \
        app_quad_ffi(x: i64) -> i64\n\npub fn quad(x: i64) -> i64 {\n    app_quad_ffi(x)\n}\n",
    );
    assert!(collect(&app, &unbridged).unserved.is_empty());
}

/// The host bridge of a `wj run` provides externs no `ffi` defines: those it names are served,
/// the others still warn.
#[test]
fn an_extern_the_host_bridge_provides_is_not_reported() {
    let tmp = tempfile::TempDir::new().unwrap();
    let app = app_and_sibling(tmp.path());
    write(
        &app.join("src/quad.wj"),
        "extern fn bridged_ffi(x: i64) -> i64\nextern fn \
        nowhere_ffi(x: i64) -> i64\nextern fn app_quad_ffi(x: i64) -> i64\n",
    );
    let all = collect(&app, &|name| name == "bridged_ffi")
        .unserved
        .join("\n");
    assert!(
        all.contains("nowhere_ffi") && !all.contains("bridged_ffi"),
        "{all}"
    );
}

/// The C library serves a symbol it has with a signature the interpreter can call; the name
/// alone is not enough.
#[cfg(unix)]
#[test]
fn a_c_library_extern_is_reported_only_when_its_signature_cannot_be_called() {
    let tmp = tempfile::TempDir::new().unwrap();
    let app = app_and_sibling(tmp.path());
    write(
        &app.join("src/quad.wj"),
        "extern fn abs(x: i32) -> i32\nextern fn getpid() -> i32\n\
        extern fn strlen(s: string) -> i64\nextern fn app_quad_ffi(x: i64) -> i64\n",
    );
    let halves = collect(&app, &unbridged);
    let all = halves.unserved.join("\n");
    assert!(
        all.contains("`strlen`") && !all.contains("`abs`") && !all.contains("`getpid`"),
        "{all}"
    );
}

/// One cause, one warning: an extern whose body is beside a sibling's generated `ffi/mod.rs` is
/// not W0021 as well, and an extern no file defines still is.
#[test]
fn a_siblings_generated_ffi_mod_rs_is_the_one_warning_for_what_its_files_define() {
    let tmp = tempfile::TempDir::new().unwrap();
    let app = app_and_sibling(tmp.path());
    write(&tmp.path().join("sib/ffi/mod.rs"), &built_mod_rs("helper"));
    write(
        &app.join("src/quad.wj"),
        "extern fn sib_twice_ffi(x: i64) -> i64\nextern fn \
        nowhere_ffi(x: i64) -> i64\nextern fn app_quad_ffi(x: i64) -> i64\n",
    );
    let halves = collect(&app, &unbridged);
    assert!(halves.problems.is_empty(), "{:?}", halves.problems);
    assert_eq!(halves.crates.len(), 1, "the app's own Rust half is served");
    assert_eq!(halves.unserved.len(), 2, "{:?}", halves.unserved);
    let (built, undefined) = (&halves.unserved[0], &halves.unserved[1]);
    assert!(
        built.contains("[ffi.extern_fn]") && built.contains("1 `extern fn`(s) of `sib`"),
        "{built}"
    );
    assert!(
        undefined.contains("W0021") && undefined.contains("nowhere_ffi"),
        "{undefined}"
    );
}

/// A Cargo entry for a Windjammer package (any spelling of its path) is never copied into the
/// generated crate's manifest: the host links the sibling itself, from its generated
/// manifest.
#[test]
fn a_cargo_entry_for_a_windjammer_package_is_not_copied_into_the_crate_manifest() {
    let tmp = tempfile::TempDir::new().unwrap();
    let app = app_and_sibling(tmp.path());
    for path in ["../sib", "../sib/build", "../sib/gen"] {
        write(
            &app.join("Cargo.toml"),
            &format!(
                "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n\
                [lib]\npath = \"lib.rs\"\n\n[dependencies]\nsib = {{ path = \"{path}\" }}\n"
            ),
        );
        let halves = collect(&app, &unbridged);
        let manifest = &halves
            .crates
            .iter()
            .find(|c| c.dir_name == "wj_pkg_app")
            .unwrap()
            .cargo_toml;
        assert!(!manifest.contains("sib"), "{path}: {manifest}");
    }
}

/// A hand-written Rust crate that sits inside a Windjammer package's directory (no generator
/// marker in its manifest) is an ordinary Rust dependency: it stays in the generated crate's
/// manifest, at its absolute path.
#[test]
fn a_hand_written_crate_inside_a_package_stays_in_the_crate_manifest() {
    let tmp = tempfile::TempDir::new().unwrap();
    let app = app_and_sibling(tmp.path());
    write(
        &tmp.path().join("sib/ffi-sys/Cargo.toml"),
        "[package]\nname = \"ffi-sys\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    write(&tmp.path().join("sib/ffi-sys/src/lib.rs"), "");
    write(
        &app.join("Cargo.toml"),
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n\
        [lib]\npath = \"lib.rs\"\n\n[dependencies]\nffi-sys = { path = \"../sib/ffi-sys\" }\n",
    );
    let halves = collect(&app, &unbridged);
    let manifest = &halves
        .crates
        .iter()
        .find(|c| c.dir_name == "wj_pkg_app")
        .unwrap()
        .cargo_toml;
    assert!(manifest.contains("ffi-sys = "), "{manifest}");
}

/// A `mod.rs` as the compiled build writes it for a directory whose only module is `module`
/// (the real writer).
fn built_mod_rs(module: &str) -> String {
    let out = tempfile::tempdir().unwrap();
    write(
        &out.path().join(format!("{module}.rs")),
        "pub fn made() {}\n",
    );
    crate::build_utils::generate_mod_file(out.path()).unwrap();
    std::fs::read_to_string(out.path().join("mod.rs")).unwrap()
}

/// A hybrid package named `pkg` whose Cargo `lib.rs` is `lib`.
fn package(lib: &str) -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    write(
        &tmp.path().join("wj.toml"),
        "[package]\nname = \"pkg\"\nversion = \"0.1.0\"\n",
    );
    write(
        &tmp.path().join("Cargo.toml"),
        "[package]\nname = \"pkg\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    write(&tmp.path().join("src/lib.rs"), lib);
    tmp
}

const VERSIONING_WJ: &str =
    "extern fn pkg_api_version() -> i64\n\npub fn version() -> i64 {\n    pkg_api_version()\n}\n";
const VERSIONING_RS: &str =
    "#[no_mangle]\npub extern \"C\" fn pkg_api_version() -> i64 {\n    7\n}\n";

/// A package whose `ffi/mod.rs` is checked-in build output for a module that exists only as
/// `.wj`.
fn package_with_built_ffi() -> tempfile::TempDir {
    let tmp = package("mod ffi;\n");
    write(&tmp.path().join("src/ffi/versioning.wj"), VERSIONING_WJ);
    write(
        &tmp.path().join("src/ffi/mod.rs"),
        &built_mod_rs("versioning"),
    );
    tmp
}

/// The warnings a run prints while it prepares the host. Only for a package that needs no host,
/// so cargo never runs.
fn warnings_without_a_host(root: &Path) -> Vec<String> {
    assert!(
        collect(root, &unbridged).crates.is_empty(),
        "the package needs a host build"
    );
    let mut lines = Vec::new();
    let host = crate::cli::crate_host_build::ensure(
        root,
        crate::package::Entry::Run,
        &[],
        &unbridged,
        Output::default(),
        &mut |l| lines.push(l.to_string()),
    )
    .unwrap();
    assert!(host.is_none());
    lines
}

#[test]
fn a_generated_ffi_mod_rs_is_not_mounted_and_is_warned_about_once() {
    let tmp = package_with_built_ffi();
    let halves = collect(tmp.path(), &unbridged);
    assert!(halves.crates.is_empty(), "{}", halves.crates[0].lib_rs);
    assert!(halves.sigs.is_empty());
    assert_eq!(halves.unserved.len(), 1, "{:?}", halves.unserved);
    let file = tmp.path().join("src").join("ffi").join("mod.rs");
    assert!(
        halves.unserved[0].contains(&file.display().to_string()),
        "{}",
        halves.unserved[0]
    );
    // the id the load warning and the failing call carry
    assert!(
        halves.unserved[0].contains("1 `extern fn`(s)")
            && halves.unserved[0].contains("[ffi.extern_fn]"),
        "{}",
        halves.unserved[0]
    );

    assert_eq!(
        warnings_without_a_host(tmp.path()),
        [format!("warning: {}", halves.unserved[0])]
    );
}

#[test]
fn a_hand_written_ffi_mod_rs_is_mounted() {
    let tmp = package("mod ffi;\n");
    write(&tmp.path().join("src/versioning.wj"), VERSIONING_WJ);
    write(
        &tmp.path().join("src/ffi/mod.rs"),
        "// Module declarations\npub mod versioning;\n",
    );
    write(&tmp.path().join("src/ffi/versioning.rs"), VERSIONING_RS);
    let halves = collect(tmp.path(), &unbridged);
    assert!(halves.unserved.is_empty(), "{:?}", halves.unserved);
    assert_eq!(halves.crates.len(), 1);
    assert!(
        halves.crates[0].lib_rs.contains("pub mod ffi;"),
        "{}",
        halves.crates[0].lib_rs
    );
    assert_eq!(
        halves.crates[0].inputs.len(),
        2,
        "{:?}",
        halves.crates[0].inputs
    );
    assert_eq!(
        halves
            .sigs
            .iter()
            .map(|s| s.name.as_str())
            .collect::<Vec<_>>(),
        ["extern::pkg_api_version"]
    );
}

/// `src/trace/mod.rs` declares a module of the package; the `.wj` sources call it as
/// `crate::trace::..`.
fn package_with_trace(mod_rs: &str) -> tempfile::TempDir {
    let tmp = package("mod trace;\n");
    write(
        &tmp.path().join("src/report.wj"),
        "use crate::trace::frame_count\n\npub fn frames() -> i64 {\n    frame_count()\n}\n",
    );
    write(&tmp.path().join("src/trace/mod.rs"), mod_rs);
    tmp
}

#[test]
fn a_generated_module_mod_rs_is_not_mounted_and_is_warned_about_once() {
    // `trace/` holds only `frames.wj` and the checked-in build output, no `mod.wj`
    let tmp = package_with_trace(&built_mod_rs("frames"));
    write(
        &tmp.path().join("src/trace/frames.wj"),
        "pub fn frame_count() -> i64 {\n    1\n}\n",
    );
    let halves = collect(tmp.path(), &unbridged);
    assert!(halves.crates.is_empty(), "{}", halves.crates[0].lib_rs);
    assert_eq!(halves.unserved.len(), 1, "{:?}", halves.unserved);
    let file = tmp.path().join("src").join("trace").join("mod.rs");
    assert!(
        halves.unserved[0].contains(&file.display().to_string())
            && halves.unserved[0].contains("`crate::trace`"),
        "{}",
        halves.unserved[0]
    );
    assert_eq!(
        warnings_without_a_host(tmp.path()),
        [format!("warning: {}", halves.unserved[0])]
    );

    // hand-written Rust elsewhere in the package is still served, without the generated module
    write(&tmp.path().join("src/lib.rs"), "mod trace;\nmod clock;\n");
    write(
        &tmp.path().join("src/clock.rs"),
        "pub fn ticks() -> i64 {\n    2\n}\n",
    );
    write(
        &tmp.path().join("src/timer.wj"),
        "use crate::clock::ticks\n\npub fn now() -> i64 {\n    ticks()\n}\n",
    );
    let halves = collect(tmp.path(), &unbridged);
    assert_eq!(halves.crates.len(), 1);
    let lib_rs = &halves.crates[0].lib_rs;
    assert!(
        lib_rs.contains("pub mod clock;") && !lib_rs.contains("pub mod trace;"),
        "{lib_rs}"
    );
    assert_eq!(halves.unserved.len(), 1, "{:?}", halves.unserved);
}

#[test]
fn a_hand_written_module_mod_rs_is_mounted() {
    let tmp = package_with_trace("// Module declarations\nmod counter;\npub fn frame_count() -> i64 {\n    counter::COUNT\n}\n");
    write(
        &tmp.path().join("src/trace/counter.rs"),
        "pub const COUNT: i64 = 3;\n",
    );
    let halves = collect(tmp.path(), &unbridged);
    assert!(halves.unserved.is_empty(), "{:?}", halves.unserved);
    assert_eq!(halves.crates.len(), 1);
    assert!(
        halves.crates[0].lib_rs.contains("pub mod trace;"),
        "{}",
        halves.crates[0].lib_rs
    );
    assert_eq!(
        halves.crates[0].inputs.len(),
        2,
        "{:?}",
        halves.crates[0].inputs
    );
    assert_eq!(
        halves
            .sigs
            .iter()
            .map(|s| s.name.as_str())
            .collect::<Vec<_>>(),
        ["trace::frame_count"]
    );
}

const VF_WJ: &str = "use crate::vf::make\n\npub fn three() -> i64 {\n    make(3)\n}\n";

/// The `lib.rs` of the one host crate `collect` writes for the package at `root`.
fn host_lib_rs(root: &Path) -> String {
    let halves = collect(root, &unbridged);
    assert_eq!(halves.crates.len(), 1, "{:?}", halves.unserved);
    halves.crates[0].lib_rs.clone()
}

#[test]
fn a_rust_module_used_by_a_mounted_one_is_mounted_too() {
    let tmp = package("pub mod simple_vnode;\npub mod vf;\n");
    write(
        &tmp.path().join("src/simple_vnode.rs"),
        "pub struct V(pub u32);\n",
    );
    write(
        &tmp.path().join("src/vf.rs"),
        "use crate::simple_vnode::V;\npub fn make(n: u32) -> u32 {\n    V(n).0\n}\n",
    );
    write(&tmp.path().join("src/vf_test.wj"), VF_WJ);
    let lib_rs = host_lib_rs(tmp.path());
    assert!(
        lib_rs.contains("pub mod vf;") && lib_rs.contains("pub mod simple_vnode;"),
        "{lib_rs}"
    );
}

#[test]
fn the_closure_follows_groups_globs_renames_and_chains() {
    let tmp = package("mod a;\nmod b;\nmod c;\nmod d;\nmod e;\nmod f;\n");
    write(
        &tmp.path().join("src/vf.wj"),
        "use crate::a::make\n\npub fn three() -> i64 {\n    make(3)\n}\n",
    );
    write(
        &tmp.path().join("src/a.rs"),
        "use crate::{b::X, c as cc};\npub fn make(n: i64) -> i64 {\n    n + X\n}\n",
    );
    write(
        &tmp.path().join("src/b.rs"),
        "pub use crate::d::*;\npub const X: i64 = 1;\n",
    );
    write(
        &tmp.path().join("src/c.rs"),
        "pub fn c() -> i64 {\n    crate::e::e()\n}\n",
    );
    write(&tmp.path().join("src/d.rs"), "pub fn d() {}\n");
    write(
        &tmp.path().join("src/e.rs"),
        "pub fn e() -> i64 {\n    1\n}\n",
    );
    write(&tmp.path().join("src/f.rs"), "pub fn f() {}\n");
    let lib_rs = host_lib_rs(tmp.path());
    for m in ["a", "b", "c", "d", "e"] {
        assert!(lib_rs.contains(&format!("pub mod {m};")), "{m}: {lib_rs}");
    }
    assert!(!lib_rs.contains("pub mod f;"), "{lib_rs}");
}

#[test]
fn a_mention_in_a_comment_or_string_mounts_nothing() {
    let tmp = package("mod simple_vnode;\nmod clock;\nmod vf;\n");
    write(
        &tmp.path().join("src/simple_vnode.rs"),
        "pub struct V(pub u32);\n",
    );
    write(
        &tmp.path().join("src/clock.rs"),
        "pub fn ticks() -> i64 {\n    2\n}\n",
    );
    // `.wj`: `crate::simple_vnode` only in a comment, `crate::clock` only in a string
    write(
        &tmp.path().join("src/vf_test.wj"),
        &format!(
            "// crate::simple_vnode is not \
        imported\n{VF_WJ}\npub fn s() -> string {{\n    \"use crate::clock::ticks\"\n}}\n"
        ),
    );
    // `.rs`: the same two mentions, in a comment and a string
    write(
        &tmp.path().join("src/vf.rs"),
        "// use crate::simple_vnode::V;\npub fn make(n: u32) \
        -> u32 {\n    let _ = \"crate::clock::ticks\";\n    n\n}\n",
    );
    let lib_rs = host_lib_rs(tmp.path());
    assert!(lib_rs.contains("pub mod vf;"), "{lib_rs}");
    assert!(
        !lib_rs.contains("simple_vnode") && !lib_rs.contains("clock"),
        "{lib_rs}"
    );
}

#[test]
fn a_crate_path_in_a_body_is_a_parsed_use_of_the_module() {
    let tmp = package("mod clock;\nmod vf;\n");
    write(
        &tmp.path().join("src/clock.rs"),
        "pub fn ticks() -> i64 {\n    2\n}\n",
    );
    write(
        &tmp.path().join("src/vf.rs"),
        "pub fn make(n: u32) -> u32 {\n    n\n}\n",
    );
    write(
        &tmp.path().join("src/a_test.wj"),
        "pub fn three() -> i64 {\n    crate::clock::ticks()\n}\n",
    );
    let lib_rs = host_lib_rs(tmp.path());
    assert!(
        lib_rs.contains("pub mod clock;") && !lib_rs.contains("pub mod vf;"),
        "{lib_rs}"
    );
}

const CLOCK_RS: &str = "pub fn ticks() -> i64 {\n    2\n}\n";

/// A package whose `vf.wj` calls `crate::vf::make`, with the Cargo `lib.rs` `lib` and `vf.rs` =
/// `body` + `make`.
fn vf_package(lib: &str, body: &str) -> tempfile::TempDir {
    let tmp = package(lib);
    write(&tmp.path().join("src/vf_test.wj"), VF_WJ);
    write(
        &tmp.path().join("src/vf.rs"),
        &format!("{body}\npub fn make(n: u32) -> u32 {{\n    n\n}}\n"),
    );
    tmp
}

/// The attribute lines directly above `pub mod {m};` in a generated `lib.rs`.
fn mount_attrs(lib_rs: &str, m: &str) -> Vec<String> {
    let lines: Vec<&str> = lib_rs.lines().collect();
    let i = lines
        .iter()
        .position(|l| *l == format!("pub mod {m};"))
        .unwrap_or_else(|| panic!("{m} is not mounted: {lib_rs}"));
    lines[..i]
        .iter()
        .rev()
        .take_while(|l| l.starts_with("#["))
        .map(|l| l.to_string())
        .collect()
}

fn mounted(lib_rs: &str, m: &str) -> bool {
    lib_rs.lines().any(|l| l == format!("pub mod {m};"))
}

#[test]
fn a_use_in_a_wj_body_mounts_the_module() {
    let tmp = package("mod clock;\nmod vf;\n");
    write(&tmp.path().join("src/clock.rs"), CLOCK_RS);
    write(
        &tmp.path().join("src/vf.rs"),
        "pub fn make(n: u32) -> u32 {\n    n\n}\n",
    );
    write(
        &tmp.path().join("src/a_test.wj"),
        "pub fn three() -> i64 {\n    use crate::clock::ticks\n    ticks()\n}\n",
    );
    let lib_rs = host_lib_rs(tmp.path());
    assert!(
        mounted(&lib_rs, "clock") && !mounted(&lib_rs, "vf"),
        "{lib_rs}"
    );
}

#[test]
fn a_mod_rs_brings_its_declared_children_and_not_stray_files() {
    let tmp = package("mod trace;\n");
    write(
        &tmp.path().join("src/report.wj"),
        "use crate::trace::frame_count\n\npub fn frames() -> i64 {\n    frame_count()\n}\n",
    );
    write(
        &tmp.path().join("src/trace/mod.rs"),
        "mod counter;\npub fn frame_count() -> i64 {\n    counter::COUNT\n}\n",
    );
    write(
        &tmp.path().join("src/trace/counter.rs"),
        "pub const COUNT: i64 = 3;\n",
    );
    write(
        &tmp.path().join("src/trace/stray.rs"),
        "pub const STRAY: i64 = 4;\n",
    );
    let halves = collect(tmp.path(), &unbridged);
    let names: Vec<String> = halves.crates[0]
        .inputs
        .iter()
        .map(|f| f.file_name().unwrap().to_string_lossy().to_string())
        .collect();
    assert_eq!(
        names,
        ["mod.rs", "counter.rs"],
        "{:?}",
        halves.crates[0].inputs
    );
    assert!(!halves.key_text().contains("STRAY"));
}

#[test]
fn the_closure_skips_ffi_wj_backed_and_build_output_modules_with_a_note_each() {
    let tmp = vf_package(
        "mod ffi;\nmod wjmod;\nmod built;\nmod vf;\n",
        "use crate::ffi::f;\nuse crate::wjmod::g;\nuse crate::built::h;\n",
    );
    write(&tmp.path().join("src/ffi/mod.rs"), "pub fn f() {}\n");
    write(&tmp.path().join("src/wjmod.rs"), "pub fn g() {}\n");
    write(&tmp.path().join("src/wjmod.wj"), "pub fn g() {\n}\n");
    write(&tmp.path().join("src/built/mod.rs"), &built_mod_rs("h"));
    let halves = collect(tmp.path(), &unbridged);
    let lib_rs = &halves.crates[0].lib_rs;
    for m in ["ffi", "wjmod", "built"] {
        assert!(!mounted(lib_rs, m), "{m}: {lib_rs}");
        let note = halves
            .unserved
            .iter()
            .find(|n| n.contains(&format!("`crate::{m}`")));
        let note = note.unwrap_or_else(|| panic!("no note for {m}: {:?}", halves.unserved));
        assert!(note.contains("vf.rs"), "{note}");
    }
    assert_eq!(halves.unserved.len(), 3, "{:?}", halves.unserved);
}

#[test]
fn a_cycle_of_uses_mounts_each_module_once() {
    let tmp = package("mod a;\nmod b;\nmod vf;\n");
    write(&tmp.path().join("src/vf_test.wj"), VF_WJ);
    write(
        &tmp.path().join("src/vf.rs"),
        "use crate::a::A;\npub fn make(n: u32) -> u32 {\n    n\n}\n",
    );
    write(
        &tmp.path().join("src/a.rs"),
        "use crate::b::B;\npub struct A;\n",
    );
    write(
        &tmp.path().join("src/b.rs"),
        "use crate::a::A;\npub struct B;\n",
    );
    let lib_rs = host_lib_rs(tmp.path());
    for m in ["vf", "a", "b"] {
        assert_eq!(
            lib_rs.matches(&format!("pub mod {m};")).count(),
            1,
            "{m}: {lib_rs}"
        );
    }
}

#[test]
fn closure_files_are_inputs_of_the_host_key() {
    let tmp = vf_package("mod clock;\nmod vf;\n", "use crate::clock::ticks;\n");
    write(&tmp.path().join("src/clock.rs"), CLOCK_RS);
    let before = collect(tmp.path(), &unbridged);
    assert!(
        before.crates[0]
            .inputs
            .iter()
            .any(|f| f.ends_with("clock.rs")),
        "{:?}",
        before.crates[0].inputs
    );
    // the key reads the files when asked, so take it before the rewrite
    let before_key = before.key_text();
    write(
        &tmp.path().join("src/clock.rs"),
        "pub fn ticks() -> i64 {\n    3\n}\n",
    );
    let after = collect(tmp.path(), &unbridged);
    assert_ne!(before_key, after.key_text());
}

#[test]
fn a_cfg_on_the_mod_item_is_carried_onto_the_mount() {
    let tmp = vf_package(
        "mod vf;\n#[cfg(feature = \"web\")]\nmod web;\n#[cfg(target_os = \"linux\")]\nmod \
            plat;\n",
        "use crate::web::w;\nuse crate::plat::p;\n",
    );
    write(&tmp.path().join("src/web.rs"), "pub fn w() {}\n");
    write(&tmp.path().join("src/plat.rs"), "pub fn p() {}\n");
    let lib_rs = host_lib_rs(tmp.path());
    assert!(
        mount_attrs(&lib_rs, "web").contains(&"#[cfg(feature = \"web\")]".to_string()),
        "{lib_rs}"
    );
    assert!(
        mount_attrs(&lib_rs, "plat").contains(&"#[cfg(target_os = \"linux\")]".to_string()),
        "{lib_rs}"
    );
    // a module without a gate gets only its `#[path]`
    let vf = mount_attrs(&lib_rs, "vf");
    assert_eq!(vf.len(), 1, "{lib_rs}");
    assert!(vf[0].starts_with("#[path = "), "{lib_rs}");
}

/// The package's Cargo.toml with `extra` (`[features]`, `[dependencies]`) after the package
/// table.
fn with_cargo(tmp: &tempfile::TempDir, extra: &str) {
    write(
        &tmp.path().join("Cargo.toml"),
        &format!("[package]\nname = \"pkg\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n{extra}"),
    );
}

/// `vf` as the seed module (the `.wj` imports it), declared with `decl`.
fn seed_vf(decl: &str, cargo_extra: &str) -> tempfile::TempDir {
    let tmp = package(&format!("{decl}\n"));
    with_cargo(&tmp, cargo_extra);
    write(&tmp.path().join("src/vf_test.wj"), VF_WJ);
    write(
        &tmp.path().join("src/vf.rs"),
        "pub fn make(n: u32) -> u32 {\n    n\n}\n",
    );
    tmp
}

#[test]
fn a_seed_module_whose_cfg_is_off_has_no_signatures_and_a_note() {
    // `web` is not a default feature: the module is compiled out, so a signature for it could
    // not build
    let tmp = seed_vf(
        "#[cfg(feature = \"web\")]\nmod vf;",
        "[features]\ndefault = []\nweb = []\n",
    );
    let halves = collect(tmp.path(), &unbridged);
    let sigs: Vec<&str> = halves.sigs.iter().map(|s| s.name.as_str()).collect();
    assert!(sigs.is_empty() && halves.crates.is_empty(), "{sigs:?}");
    assert!(
        halves
            .unserved
            .iter()
            .any(|n| n.contains("`crate::vf`") && n.contains("#[cfg(feature = \"web\")]")),
        "{:?}",
        halves.unserved
    );
}

#[test]
fn a_seed_module_whose_cfg_is_on_is_gated_and_the_host_gets_the_features() {
    let tmp = seed_vf(
        "#[cfg(feature = \"web\")]\nmod vf;",
        "[features]\ndefault = [\"web\"]\nweb = []\n",
    );
    let halves = collect(tmp.path(), &unbridged);
    assert!(halves.unserved.is_empty(), "{:?}", halves.unserved);
    let krate = &halves.crates[0];
    assert!(
        mount_attrs(&krate.lib_rs, "vf").contains(&"#[cfg(feature = \"web\")]".to_string()),
        "{}",
        krate.lib_rs
    );
    assert!(
        krate.cargo_toml.contains("[features]"),
        "{}",
        krate.cargo_toml
    );
    assert!(
        krate.cargo_toml.contains("default = [\"web\"]") && krate.cargo_toml.contains("web = []"),
        "{}",
        krate.cargo_toml
    );
    assert_eq!(
        halves
            .sigs
            .iter()
            .map(|s| s.name.as_str())
            .collect::<Vec<_>>(),
        ["vf::make"]
    );
}

#[test]
fn a_seed_cfg_is_decided_by_the_default_features_and_the_target_of_the_binary() {
    let cases = [
        ("feature = \"web\"", true),
        ("feature = \"gone\"", false),
        ("target_os = \"no_such_os\"", false),
        ("not(target_os = \"no_such_os\")", true),
        ("any(unix, windows)", true),
        ("all(unix, windows)", false),
        ("not(test)", true),
        ("test", false),
        ("doc", false),
        ("miri", false),
        ("not(doc)", true),
        ("target_env = \"no_such_env\"", false),
        ("target_vendor = \"no_such_vendor\"", false),
        ("target_family = \"no_such_family\"", false),
        (
            "all(feature = \"web\", not(target_os = \"no_such_os\"))",
            true,
        ),
    ];
    for (cfg, on) in cases {
        let tmp = seed_vf(
            &format!("#[cfg({cfg})]\nmod vf;"),
            "[features]\ndefault = [\"web\"]\nweb = []\n",
        );
        let halves = collect(tmp.path(), &unbridged);
        assert_eq!(
            !halves.sigs.is_empty(),
            on,
            "cfg({cfg}): {:?}",
            halves.unserved
        );
    }
}

#[test]
fn the_host_features_leave_out_what_names_a_windjammer_dependency() {
    let tmp = seed_vf(
        "mod vf;",
        "[dependencies]\nsibling = { path = \"sibling\", optional = true }\n\n[features]\n\
            default = [\"web\"]\nweb = [\"dep:sibling\", \"extra\"]\nextra = []\nfast = \
            [\"sibling/fast\", \"extra\"]\nonly = [\"sibling\"]\n",
    );
    write(
        &tmp.path().join("sibling/wj.toml"),
        "[package]\nname = \"sibling\"\nversion = \"0.1.0\"\n",
    );
    let halves = collect(tmp.path(), &unbridged);
    let toml = &halves.crates[0].cargo_toml;
    assert!(!toml.contains("sibling"), "{toml}");
    for line in [
        "default = [\"web\"]",
        "web = [\"extra\"]",
        "extra = []",
        "fast = [\"extra\"]",
        "only = []",
    ] {
        assert!(toml.lines().any(|l| l == line), "{line}: {toml}");
    }
}

#[test]
fn a_seed_cfg_the_host_cannot_decide_has_no_signatures_and_a_note() {
    // a flag nothing models, and one that depends on the profile of the build: neither is
    // assumed true
    for cfg in [
        "some_unmodeled_flag",
        "debug_assertions",
        "all(not(target_os = \"no_such_os\"), some_unmodeled_flag)",
        "any(target_os = \"no_such_os\", some_unmodeled_flag)",
    ] {
        let tmp = seed_vf(&format!("#[cfg({cfg})]\nmod vf;"), "");
        let halves = collect(tmp.path(), &unbridged);
        assert!(
            halves.sigs.is_empty() && halves.crates.is_empty(),
            "cfg({cfg})"
        );
        assert!(
            halves
                .unserved
                .iter()
                .any(|n| n.contains("`crate::vf`") && n.contains("cannot be decided")),
            "cfg({cfg}): {:?}",
            halves.unserved
        );
    }
    // the same flag in a part that is off anyway is still decided
    let tmp = seed_vf("#[cfg(all(test, some_unmodeled_flag))]\nmod vf;", "");
    assert!(collect(tmp.path(), &unbridged)
        .unserved
        .iter()
        .all(|n| !n.contains("cannot be decided")));
}

#[test]
fn the_cfg_of_items_inside_a_seed_module_follows_the_default_features() {
    let tmp = seed_vf(
        "mod vf;",
        "[features]\ndefault = [\"web\"]\nweb = []\nother = []\n",
    );
    write(
        &tmp.path().join("src/vf.rs"),
        "pub fn make(n: u32) -> u32 {\n    n\n}\n#[cfg(feature = \"web\")]\npub fn on(n: u32) \
            -> u32 {\n    n\n}\n#[cfg(feature = \"other\")]\npub fn off(n: u32) -> u32 {\n    \
            n\n}\n",
    );
    let halves = collect(tmp.path(), &unbridged);
    let mut names: Vec<&str> = halves.sigs.iter().map(|s| s.name.as_str()).collect();
    names.sort();
    assert_eq!(names, ["vf::make", "vf::on"]);
}

#[test]
fn a_feature_naming_a_target_only_dependency_keeps_the_dependency_and_a_dangling_one_is_dropped() {
    let tmp = seed_vf(
        "mod vf;",
        "[target.'cfg(windows)'.dependencies]\nwin_only = { path = \"win_only\", optional = \
            true }\n\n[features]\ndefault = []\nwin = [\"dep:win_only\"]\nwin2 = \
            [\"win_only/f\", \"win_only?/g\"]\nbad = [\"dep:ghost\", \"ghost2/f\", \
            \"ghost3?/f\", \"ghost4\", \"win\"]\n",
    );
    write(
        &tmp.path().join("win_only/Cargo.toml"),
        "[package]\nname = \"win_only\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    let halves = collect(tmp.path(), &unbridged);
    let toml = &halves.crates[0].cargo_toml;
    assert!(
        toml.contains("[target.\"cfg(windows)\".dependencies]"),
        "{toml}"
    );
    assert!(
        toml.lines()
            .any(|l| l.starts_with("win_only = { ") && l.contains("optional = true")),
        "{toml}"
    );
    for line in [
        "win = [\"dep:win_only\"]",
        "win2 = [\"win_only/f\", \"win_only?/g\"]",
        "bad = [\"win\"]",
    ] {
        assert!(toml.lines().any(|l| l == line), "{line}: {toml}");
    }
    assert!(!toml.contains("ghost"), "{toml}");
}

#[test]
fn a_target_key_with_a_combining_accent_is_written_as_a_valid_toml_key() {
    // `{:?}` would write the combining accent as `\u{301}`, which TOML does not accept
    let key = "cfg(target_os = \"e\u{301}\")";
    let tmp = seed_vf(
        "mod vf;",
        &format!(
            "[target.'{key}'.dependencies]\nwin_only = {{ path = \"win_only\", optional = \
            true }}\n"
        ),
    );
    write(
        &tmp.path().join("win_only/Cargo.toml"),
        "[package]\nname = \"win_only\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    let halves = collect(tmp.path(), &unbridged);
    let toml = &halves.crates[0].cargo_toml;
    let doc: toml::Value = toml::from_str(toml).unwrap_or_else(|e| panic!("{e}: {toml}"));
    let deps = doc["target"][key]["dependencies"].as_table().unwrap();
    assert!(deps.contains_key("win_only"), "{toml}");
}

#[test]
fn the_runtime_line_is_valid_toml_for_a_path_with_a_combining_accent() {
    let line = runtime_line(Path::new("/rt/e\u{301}/runtime"), &["web", "fs\\x"]);
    let doc: toml::Value = toml::from_str(&line).unwrap_or_else(|e| panic!("{e}: {line}"));
    let dep = &doc["windjammer-runtime"];
    assert_eq!(dep["path"].as_str(), Some("/rt/e\u{301}/runtime"), "{line}");
    assert_eq!(dep["features"][1].as_str(), Some("fs\\x"), "{line}");
}

#[test]
fn the_feature_allowlist_drops_implicit_features_of_dep_forms_and_dep_forms_of_plain_deps() {
    let cargo: toml::Value = toml::from_str(
        "[features]\nuses_dep = [\"dep:opt\"]\nimplicit = [\"opt\"]\nimplicit2 = [\"opt2\"]\n\
            plain = [\"dep:plain_dep\"]\nunwritten = [\"dep:gone\"]\n",
    )
    .unwrap();
    let written = BTreeMap::from([
        ("opt".to_string(), true),
        ("opt2".to_string(), true),
        ("plain_dep".to_string(), false),
    ]);
    let table = feature_table(&cargo, &written);
    // `dep:opt` exists, so `opt` is no longer an implicit feature and the bare entry is
    // dropped; `opt2` has no `dep:` form, so its implicit feature stays
    assert_eq!(table["uses_dep"], ["dep:opt"]);
    assert!(table["implicit"].is_empty(), "{table:?}");
    assert_eq!(table["implicit2"], ["opt2"]);
    // `dep:` needs an optional, written dependency
    assert!(table["plain"].is_empty(), "{table:?}");
    assert!(table["unwritten"].is_empty(), "{table:?}");
}

#[test]
fn dep_feature_entries_enable_the_optional_dependency_unless_weak_or_plain() {
    let written = BTreeMap::from([
        ("x".to_string(), true),
        ("y".to_string(), false),
        ("z".to_string(), true),
    ]);
    let closure = |features: &str| {
        let cargo: toml::Value =
            toml::from_str(&format!("[features]\ndefault = [\"t\"]\n{features}")).unwrap();
        enabled_features(&cargo, &written)
    };
    // `x/f` on an optional `x` turns on the implicit feature `x`
    let a = closure("t = [\"x/f\"]\n");
    assert!(a.contains("x"), "{a:?}");
    // `x?/f` does not
    let b = closure("t = [\"x?/f\"]\n");
    assert!(!b.contains("x"), "{b:?}");
    // `dep:x` enables the dependency, not a feature named `x`
    let c = closure("t = [\"dep:x\"]\n");
    assert!(!c.contains("x"), "{c:?}");
    // a plain dependency has no feature to enable
    let d = closure("t = [\"y/f\"]\n");
    assert!(!d.contains("y"), "{d:?}");
    // `dep:z` elsewhere removes the implicit feature `z`, so `z/f` does not turn it on
    let e = closure("t = [\"z/f\"]\nu = [\"dep:z\"]\n");
    assert!(!e.contains("z"), "{e:?}");
}

#[test]
fn same_name_declarations_are_all_mounted_each_with_its_gate_and_its_uses_followed() {
    // `vf.rs` reaches `crate::sys`, declared once per platform; each file uses a module of its
    // own
    let tmp = vf_package(
        "mod vf;\nmod ua;\nmod ub;\n#[cfg(unix)]\nmod sys;\n#[cfg(windows)]\n#[path = \
            \"sys_win.rs\"]\nmod sys;\n",
        "use crate::sys::id;\n",
    );
    write(
        &tmp.path().join("src/sys.rs"),
        "use crate::ua::A;\npub fn id() -> i64 {\n    1\n}\n",
    );
    write(
        &tmp.path().join("src/sys_win.rs"),
        "use crate::ub::B;\npub fn id() -> i64 {\n    2\n}\n",
    );
    write(&tmp.path().join("src/ua.rs"), "pub struct A;\n");
    write(&tmp.path().join("src/ub.rs"), "pub struct B;\n");
    let halves = collect(tmp.path(), &unbridged);
    let krate = &halves.crates[0];
    let lib_rs = &krate.lib_rs;
    assert_eq!(
        lib_rs.lines().filter(|l| *l == "pub mod sys;").count(),
        2,
        "{lib_rs}"
    );
    assert!(
        lib_rs.contains("#[cfg(unix)]\n#[path = ") && lib_rs.contains("#[cfg(windows)]\n#[path = "),
        "{lib_rs}"
    );
    assert!(
        lib_rs.contains("sys.rs\"") && lib_rs.contains("sys_win.rs\""),
        "{lib_rs}"
    );
    assert!(mounted(lib_rs, "ua") && mounted(lib_rs, "ub"), "{lib_rs}");
    for f in ["sys.rs", "sys_win.rs", "ua.rs", "ub.rs"] {
        assert_eq!(
            krate.inputs.iter().filter(|i| i.ends_with(f)).count(),
            1,
            "{f}: {:?}",
            krate.inputs
        );
    }
}

#[test]
fn same_name_seed_declarations_give_one_set_of_signatures() {
    // the second declaration is the one whose gate is on; the first is compiled out
    let tmp = package(
        "mod vf;\n#[cfg(target_os = \"no_such_os\")]\nmod sys;\n\
        #[cfg(not(target_os = \"no_such_os\"))]\n#[path = \"sys_b.rs\"]\nmod sys;\n",
    );
    write(
        &tmp.path().join("src/sys_test.wj"),
        "use crate::sys::id\n\npub fn one() -> i64 {\n    id()\n}\n",
    );
    write(
        &tmp.path().join("src/vf.rs"),
        "pub fn make(n: u32) -> u32 {\n    n\n}\n",
    );
    write(
        &tmp.path().join("src/sys.rs"),
        "pub fn id() -> i64 {\n    1\n}\n",
    );
    write(
        &tmp.path().join("src/sys_b.rs"),
        "pub fn id() -> i64 {\n    2\n}\n",
    );
    let halves = collect(tmp.path(), &unbridged);
    assert!(halves.unserved.is_empty(), "{:?}", halves.unserved);
    assert_eq!(
        halves
            .sigs
            .iter()
            .map(|s| s.name.as_str())
            .collect::<Vec<_>>(),
        ["sys::id"]
    );
    assert_eq!(
        halves.crates[0]
            .lib_rs
            .lines()
            .filter(|l| *l == "pub mod sys;")
            .count(),
        2,
        "{}",
        halves.crates[0].lib_rs
    );

    // one file declared twice with both gates on (`web` is a default feature): the signatures
    // are written once
    with_cargo(&tmp, "[features]\ndefault = [\"web\"]\nweb = []\n");
    write(
        &tmp.path().join("src/lib.rs"),
        "mod vf;\n#[cfg(feature = \"web\")]\n#[path = \
        \"sys_b.rs\"]\nmod sys;\n#[cfg(not(feature = \"gone\"))]\n#[path = \"sys_b.rs\"]\nmod \
        sys;\n",
    );
    let halves = collect(tmp.path(), &unbridged);
    assert_eq!(
        halves
            .sigs
            .iter()
            .map(|s| s.name.as_str())
            .collect::<Vec<_>>(),
        ["sys::id"]
    );
    assert_eq!(
        halves.crates[0]
            .inputs
            .iter()
            .filter(|i| i.ends_with("sys_b.rs"))
            .count(),
        1,
        "{:?}",
        halves.crates[0].inputs
    );
}

#[test]
fn a_glob_of_the_crate_root_is_a_note_and_a_root_glob_does_not_hide_the_item_note() {
    for glob in ["use crate::*;", "use super::*;", "use super::{*};"] {
        let tmp = vf_package("mod vf;\n", glob);
        let halves = collect(tmp.path(), &unbridged);
        assert!(
            halves
                .unserved
                .iter()
                .any(|n| n.contains("vf.rs") && n.contains("glob")),
            "{glob}: {:?}",
            halves.unserved
        );
    }
    // `super::*` two modules deep is not the crate root
    let tmp = vf_package("mod vf;\nmod foo;\n", "use crate::foo::F;\n");
    write(
        &tmp.path().join("src/foo/mod.rs"),
        "mod bar;\npub struct F;\n",
    );
    write(&tmp.path().join("src/foo/bar.rs"), "use super::*;\n");
    let halves = collect(tmp.path(), &unbridged);
    assert!(
        !halves.unserved.iter().any(|n| n.contains("glob")),
        "{:?}",
        halves.unserved
    );

    // `Config` is an item of `lib.rs`; the glob re-export `pub use error::*` may or may not
    // provide it
    let tmp = vf_package(
        "mod error;\nmod vf;\npub use error::*;\npub struct Config;\n",
        "use crate::Config;\n",
    );
    write(&tmp.path().join("src/error.rs"), "pub struct Error;\n");
    let halves = collect(tmp.path(), &unbridged);
    assert!(
        halves.crates[0].lib_rs.contains("pub use crate::error::*;"),
        "{}",
        halves.crates[0].lib_rs
    );
    assert!(
        halves
            .unserved
            .iter()
            .any(|n| n.contains("`crate::Config`") && n.contains("vf.rs")),
        "{:?}",
        halves.unserved
    );
}

#[test]
fn a_root_reexport_of_a_dependency_is_reexported_and_an_unknown_one_is_a_note() {
    let tmp = vf_package(
        "mod vf;\npub use serde_like::Thing;\npub use serde_like::{Other as Renamed};\n",
        "use crate::Thing;\nuse crate::Renamed;\n",
    );
    with_cargo(&tmp, "[dependencies]\nserde-like = \"1\"\n");
    let halves = collect(tmp.path(), &unbridged);
    let lib_rs = &halves.crates[0].lib_rs;
    assert!(lib_rs.contains("pub use ::serde_like::Thing;"), "{lib_rs}");
    assert!(
        lib_rs.contains("pub use ::serde_like::Other as Renamed;"),
        "{lib_rs}"
    );
    assert!(halves.unserved.is_empty(), "{:?}", halves.unserved);

    let tmp = vf_package("mod vf;\npub use missing::Thing;\n", "use crate::Thing;\n");
    let halves = collect(tmp.path(), &unbridged);
    assert!(
        !halves.crates[0].lib_rs.contains("missing"),
        "{}",
        halves.crates[0].lib_rs
    );
    assert!(
        halves
            .unserved
            .iter()
            .any(|n| n.contains("`Thing`") && n.contains("`missing`")),
        "{:?}",
        halves.unserved
    );
}

#[test]
fn super_in_an_inline_module_is_that_module_and_one_more_super_is_the_root() {
    // in `vf.rs` (a module of the root) `inner` is `crate::vf::inner`: its `super` is `vf`, and
    // `deeper`'s third `super` is the root
    let tmp = vf_package(
        "mod vf;\nmod clock;\nmod shape;\n",
        "mod inner {\n    use super::clock::C;\n    mod deeper {\n        use \
            super::super::super::shape::S;\n    }\n}\n",
    );
    write(&tmp.path().join("src/clock.rs"), CLOCK_RS);
    write(&tmp.path().join("src/shape.rs"), "pub struct S;\n");
    let lib_rs = host_lib_rs(tmp.path());
    assert!(
        !mounted(&lib_rs, "clock") && mounted(&lib_rs, "shape"),
        "{lib_rs}"
    );
}

#[test]
fn a_use_under_cfg_test_mounts_nothing() {
    let tmp = vf_package(
        "mod vf;\nmod t1;\nmod t2;\nmod t3;\nmod t4;\nmod t5;\nmod prod;\n",
        "#[cfg(test)]\nuse crate::t1::A;\n\
         #[cfg(test)]\nmod tests {\n    use crate::t2::B;\n}\n\
         #[cfg(all(test, feature = \"x\"))]\nfn only_in_tests() {\n    crate::t3::f();\n}\n\
         struct S;\n#[cfg(test)]\nimpl S {\n    fn y() {\n        crate::t4::f();\n    }\n}\n\
         fn body() {\n    #[cfg(test)]\n    use crate::t5::C;\n}\n\
         #[cfg(not(test))]\nuse crate::prod::P;\n",
    );
    for m in ["t1", "t2", "t3", "t4", "t5", "prod"] {
        write(&tmp.path().join(format!("src/{m}.rs")), "pub fn f() {}\n");
    }
    let lib_rs = host_lib_rs(tmp.path());
    for m in ["t1", "t2", "t3", "t4", "t5"] {
        assert!(!mounted(&lib_rs, m), "{m}: {lib_rs}");
    }
    assert!(mounted(&lib_rs, "prod"), "{lib_rs}");
}

#[test]
fn a_nested_module_is_followed_and_is_a_host_key_input() {
    // `foo/mod.rs` declares `bar` (found next to it) and `baz` (by `#[path]`); both use other
    // modules
    let tmp = vf_package(
        "mod vf;\nmod foo;\nmod clock;\nmod shape;\n",
        "use crate::foo::F;\n",
    );
    write(
        &tmp.path().join("src/foo/mod.rs"),
        "mod bar;\n#[path = \"../other/baz.rs\"]\nmod baz;\npub struct F;\n",
    );
    write(
        &tmp.path().join("src/foo/bar.rs"),
        "use crate::clock::ticks;\n",
    );
    write(
        &tmp.path().join("src/other/baz.rs"),
        "use super::super::shape::S;\n",
    );
    write(&tmp.path().join("src/clock.rs"), CLOCK_RS);
    write(&tmp.path().join("src/shape.rs"), "pub struct S;\n");
    let halves = collect(tmp.path(), &unbridged);
    let lib_rs = &halves.crates[0].lib_rs;
    assert!(
        mounted(lib_rs, "clock") && mounted(lib_rs, "shape"),
        "{lib_rs}"
    );
    let inputs = &halves.crates[0].inputs;
    for f in ["bar.rs", "baz.rs", "clock.rs", "shape.rs"] {
        assert!(inputs.iter().any(|i| i.ends_with(f)), "{f}: {inputs:?}");
    }
}

#[test]
fn a_path_attribute_in_a_rs_file_is_followed() {
    let tmp = vf_package(
        "mod vf;\nmod clock;\n",
        "#[path = \"inner/deep.rs\"]\nmod deep;\n",
    );
    write(
        &tmp.path().join("src/inner/deep.rs"),
        "use crate::clock::ticks;\n",
    );
    write(&tmp.path().join("src/clock.rs"), CLOCK_RS);
    let halves = collect(tmp.path(), &unbridged);
    assert!(
        mounted(&halves.crates[0].lib_rs, "clock"),
        "{}",
        halves.crates[0].lib_rs
    );
    assert!(
        halves.crates[0]
            .inputs
            .iter()
            .any(|i| i.ends_with("deep.rs")),
        "{:?}",
        halves.crates[0].inputs
    );
}

#[test]
fn super_from_a_crate_root_module_is_the_crate_root() {
    let tmp = vf_package(
        "mod vf;\nmod clock;\nmod other;\n",
        "use super::clock::ticks;\nuse super::{other::O};\n",
    );
    write(&tmp.path().join("src/clock.rs"), CLOCK_RS);
    write(&tmp.path().join("src/other.rs"), "pub struct O;\n");
    let lib_rs = host_lib_rs(tmp.path());
    assert!(
        mounted(&lib_rs, "clock") && mounted(&lib_rs, "other"),
        "{lib_rs}"
    );
}

#[test]
fn super_inside_a_nested_module_is_not_the_crate_root() {
    // `foo/mod.rs` is depth 1; `foo/bar.rs` is depth 2, so its `super::clock` is `foo::clock`,
    // not `crate::clock`
    let tmp = vf_package("mod vf;\nmod foo;\nmod clock;\n", "use crate::foo::F;\n");
    write(
        &tmp.path().join("src/foo/mod.rs"),
        "mod bar;\npub mod clock {}\npub struct F;\n",
    );
    write(&tmp.path().join("src/foo/bar.rs"), "use super::clock::C;\n");
    write(&tmp.path().join("src/clock.rs"), CLOCK_RS);
    let lib_rs = host_lib_rs(tmp.path());
    assert!(!mounted(&lib_rs, "clock"), "{lib_rs}");
}

#[test]
fn a_crate_path_in_a_macro_is_a_use_of_the_module() {
    let tmp = vf_package(
        "mod vf;\nmod clock;\nmod fmt2;\nmod mac;\n",
        "fn show() {\n    println!(\"{}\", crate::clock::ticks());\n}\nmacro_rules! m {\n    \
            () => { crate::mac::M };\n}\nthread_local! {\n    static T: i64 = \
                crate::fmt2::f();\n}\n",
    );
    write(&tmp.path().join("src/clock.rs"), CLOCK_RS);
    write(
        &tmp.path().join("src/fmt2.rs"),
        "pub fn f() -> i64 {\n    1\n}\n",
    );
    write(&tmp.path().join("src/mac.rs"), "pub struct M;\n");
    let lib_rs = host_lib_rs(tmp.path());
    for m in ["clock", "fmt2", "mac"] {
        assert!(mounted(&lib_rs, m), "{m}: {lib_rs}");
    }
}

#[test]
fn a_root_reexport_is_followed_and_is_not_a_module() {
    let tmp = vf_package(
        "mod error;\nmod vf;\npub use error::Error;\npub struct Config;\n",
        "use crate::Error;\nuse crate::Config;\n",
    );
    write(&tmp.path().join("src/error.rs"), "pub struct Error;\n");
    let halves = collect(tmp.path(), &unbridged);
    let lib_rs = &halves.crates[0].lib_rs;
    assert!(
        mounted(lib_rs, "error") && lib_rs.contains("pub use crate::error::Error;"),
        "{lib_rs}"
    );
    assert!(
        !mounted(lib_rs, "Error") && !mounted(lib_rs, "Config"),
        "{lib_rs}"
    );
    // `Config` is an item of lib.rs itself: the host cannot mount it, and says so
    assert!(
        halves
            .unserved
            .iter()
            .any(|n| n.contains("`crate::Config`") && n.contains("vf.rs")),
        "{:?}",
        halves.unserved
    );
}

#[test]
fn a_root_reexport_chain_is_followed() {
    let tmp = vf_package(
        "mod error;\nmod kinds;\nmod vf;\npub use error::Error;\n",
        "use crate::Error;\n",
    );
    write(
        &tmp.path().join("src/error.rs"),
        "pub use crate::kinds::Kind as Error;\n",
    );
    write(&tmp.path().join("src/kinds.rs"), "pub struct Kind;\n");
    let lib_rs = host_lib_rs(tmp.path());
    assert!(
        mounted(&lib_rs, "error") && mounted(&lib_rs, "kinds"),
        "{lib_rs}"
    );
}

#[test]
fn a_wj_that_does_not_parse_is_a_note_naming_the_file_and_the_rest_still_counts() {
    let tmp = package("mod clock;\nmod vf;\n");
    write(&tmp.path().join("src/clock.rs"), CLOCK_RS);
    write(
        &tmp.path().join("src/vf.rs"),
        "pub fn make(n: u32) -> u32 {\n    n\n}\n",
    );
    write(
        &tmp.path().join("src/a_test.wj"),
        "use crate::clock::ticks\n\npub fn t() -> i64 {\n    ticks()\n}\n",
    );
    // invalid on purpose (a fixture); it mentions `extern`, which a second parse would also hit
    write(&tmp.path().join("fixtures/bad.wj"), "extern fn ((( {{{ \n");
    let halves = collect(tmp.path(), &unbridged);
    assert!(
        mounted(&halves.crates[0].lib_rs, "clock"),
        "{}",
        halves.crates[0].lib_rs
    );
    let bad: Vec<&String> = halves
        .unserved
        .iter()
        .filter(|n| n.contains("bad.wj"))
        .collect();
    assert_eq!(bad.len(), 1, "{:?}", halves.unserved);
}

/// One `.wj` file whose only `crate::<module>` mention is `body`; the module `m` is a plain
/// Rust module.
fn wj_mounts(body: &str, m: &str) {
    let tmp = package(&format!("mod {m};\nmod vf;\n"));
    write(
        &tmp.path().join(format!("src/{m}.rs")),
        "pub fn f() -> i64 {\n    1\n}\npub struct S {\n    pub a: i64,\n}\n",
    );
    write(
        &tmp.path().join("src/vf.rs"),
        "pub fn make(n: u32) -> u32 {\n    n\n}\n",
    );
    write(&tmp.path().join("src/a_test.wj"), body);
    let lib_rs = host_lib_rs(tmp.path());
    assert!(
        mounted(&lib_rs, m) && !mounted(&lib_rs, "vf"),
        "{body}: {lib_rs}"
    );
}

#[test]
fn a_trait_default_body_in_a_wj_is_walked() {
    wj_mounts(
        "trait Tick {\n    fn two(self) -> i64 {\n        crate::clock::f()\n    }\n}\n",
        "clock",
    );
}

#[test]
fn a_const_initializer_in_a_wj_is_walked() {
    wj_mounts("const LIMIT: i64 = crate::clock::f()\n", "clock");
}

#[test]
fn a_static_initializer_in_a_wj_is_walked() {
    wj_mounts("static COUNT: i64 = crate::clock::f()\n", "clock");
}

#[test]
fn a_struct_literal_path_in_a_wj_is_walked() {
    wj_mounts(
        "pub fn make() -> i64 {\n    let s = crate::shape::S { a: 1 }\n    s.a\n}\n",
        "shape",
    );
}

#[test]
fn an_item_macro_in_a_wj_is_walked() {
    wj_mounts(
        "thread_local! {\n    static T: i64 = crate::clock::f()\n}\n",
        "clock",
    );
}

mod siblings;
