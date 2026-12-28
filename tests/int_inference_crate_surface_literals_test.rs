#![cfg(any(
    not(any(
        feature = "parser_tests",
        feature = "analyzer_tests",
        feature = "codegen_tests",
        feature = "interpreter_tests",
        feature = "conformance_tests",
        feature = "integration_tests",
    )),
    feature = "analyzer_tests",
))]

//! An integer literal passed to a Rust crate's function, or written in one of its struct literals, takes the width
//! the crate's surface declares (decided by declaration: no crate or function names are matched).

use std::collections::HashMap;
use windjammer::analyzer::{FunctionSignature as AnalyzerSig, OwnershipMode, SignatureRegistry};
use windjammer::metadata::{CrateMetadata, FunctionSignature, ModuleMetadata};
use windjammer::parser::Type;
use windjammer::{analyzer, codegen, lexer, parser, type_inference, CompilationTarget};

fn ser(t: &Type) -> String {
    ModuleMetadata::serialize_type(t)
}

fn u32_t() -> Type {
    Type::Custom("u32".to_string())
}

fn i32_t() -> Type {
    Type::Custom("i32".to_string())
}

fn two_make_sig() -> FunctionSignature {
    FunctionSignature {
        params: vec![ser(&u32_t()), ser(&u32_t())],
        formal_params: Vec::new(),
        return_type: Some(ser(&Type::Custom("Two".to_string()))),
        is_associated: false,
        parent_type: None,
        param_ownership: vec!["Owned".into(), "Owned".into()],
        emitted_rust_ref_params: Some(vec![false, false]),
        string_ref_string_formal_params: None,
        forwarding_borrow_params: None,
        has_self_receiver: false,
        is_extern: false,
        is_trait_method: false,
    }
}

/// `metadata.json` as a crate surface publishes it: `fn two_make(x: u32, y: u32) -> Two` and the given structs.
fn surface_dir_with(structs: &[(&str, &str, Type)]) -> tempfile::TempDir {
    let mut meta = CrateMetadata::new();
    for (name, field, ty) in structs {
        meta.structs.insert(
            (*name).into(),
            HashMap::from([((*field).to_string(), ser(ty))]),
        );
    }
    meta.functions.insert("two_make".into(), two_make_sig());
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("metadata.json"),
        serde_json::to_string_pretty(&meta).unwrap(),
    )
    .unwrap();
    dir
}

/// The crate the integration program uses: `fn two_make(x: u32, y: u32)` and `struct Eight { h: Option<i32> }`.
fn surface_dir() -> tempfile::TempDir {
    surface_dir_with(&[("Eight", "h", Type::Option(Box::new(i32_t())))])
}

/// Rust generated for `source` with the given crates (written name -> metadata dir) reachable through the build.
fn rust_for(source: &str, crates: &[(&str, &tempfile::TempDir)]) -> String {
    let tokens = lexer::Lexer::new(source).tokenize_with_locations();
    let program =
        parser::Parser::new_with_source(tokens, "main.wj".to_string(), source.to_string())
            .parse()
            .expect("parse");
    let mut int_inference = type_inference::IntInference::new();
    int_inference.set_external_crate_metadata_paths(
        &crates
            .iter()
            .map(|(k, d)| ((*k).to_string(), d.path().to_path_buf()))
            .collect::<HashMap<_, _>>(),
    );
    int_inference.infer_program(&program);

    let (analyzed, _, _) = analyzer::Analyzer::new()
        .analyze_program(&program)
        .expect("analyze");
    let mut registry = SignatureRegistry::new();
    registry.add_function(
        "two_make".into(),
        AnalyzerSig {
            name: "two_make".into(),
            param_types: vec![u32_t(), u32_t()],
            formal_param_types: vec![u32_t(), u32_t()],
            param_ownership: vec![OwnershipMode::Owned, OwnershipMode::Owned],
            return_type: Some(Type::Custom("Two".to_string())),
            return_ownership: OwnershipMode::Owned,
            has_self_receiver: false,
            is_extern: false,
            emitted_rust_ref_params: Some(vec![false, false]),
            string_ref_string_formal_params: None,
            field_extract_params: None,
            forwarding_borrow_params: None,
        },
    );
    for (k, _) in crates {
        registry.register_crate_prefix_aliases(k);
    }
    let mut generator = codegen::CodeGenerator::new(registry, CompilationTarget::Rust);
    generator.set_int_inference(int_inference);
    generator.generate_program(&program, &analyzed)
}

fn assert_two_make_u32(rust: &str) {
    assert!(
        rust.contains("9_u32") && rust.contains("4_u32"),
        "a u32 formal of the crate's function types its literals; got:\n{rust}"
    );
}

#[test]
fn crate_function_formals_and_struct_fields_give_literals_their_declared_width() {
    let source = "use vs\nuse vs::Eight\n\nfn main() {\n    let u = vs::two_make(9, 4)\n    let e = Eight { h: Some(-4) }\n}\n";
    let rust = rust_for(source, &[("vs", &surface_dir())]);
    assert_two_make_u32(&rust);
    assert!(
        rust.contains("-4_i32"),
        "an Option<i32> field of the crate's struct types `Some(-4)`; got:\n{rust}"
    );
}

/// The integration program's shape: the generated Rust opens with `use vs::*;` and calls `vs::two_make`.
#[test]
fn glob_import_with_a_qualified_call_types_the_literals() {
    let source = "use vs::*\n\nfn main() {\n    let u = vs::two_make(9, 4)\n    let e = Eight { h: Some(-4) }\n}\n";
    let rust = rust_for(source, &[("vs", &surface_dir())]);
    assert_two_make_u32(&rust);
    assert!(rust.contains("-4_i32"), "got:\n{rust}");
}

#[test]
fn glob_import_with_a_bare_call_types_the_literals() {
    let source = "use vs::*\n\nfn main() {\n    let u = two_make(9, 4)\n}\n";
    assert_two_make_u32(&rust_for(source, &[("vs", &surface_dir())]));
}

#[test]
fn a_qualified_call_without_any_use_types_the_literals() {
    let source =
        "fn main() {\n    let u = vs::two_make(9, 4)\n    let e = vs::Eight { h: Some(-4) }\n}\n";
    let rust = rust_for(source, &[("vs", &surface_dir())]);
    assert_two_make_u32(&rust);
    assert!(rust.contains("-4_i32"), "got:\n{rust}");
}

#[test]
fn a_bare_crate_use_with_a_qualified_call_types_the_literals() {
    let source = "use vs\n\nfn main() {\n    let u = vs::two_make(9, 4)\n}\n";
    assert_two_make_u32(&rust_for(source, &[("vs", &surface_dir())]));
}

#[test]
fn an_aliased_crate_types_the_literals_of_calls_and_struct_literals() {
    let source = "use vs as v\n\nfn main() {\n    let u = v::two_make(9, 4)\n    let e = v::Eight { h: Some(-4) }\n}\n";
    let rust = rust_for(source, &[("vs", &surface_dir())]);
    assert_two_make_u32(&rust);
    assert!(rust.contains("-4_i32"), "got:\n{rust}");
}

/// A project module's `Eight` of another field type is never mistaken for the crate's `use vs::Eight`.
#[test]
fn a_project_struct_with_the_crates_name_does_not_capture_the_crates_literals() {
    let source = "use vs::Eight\n\nmod foo {\n    pub struct Eight {\n        pub h: Option<i64>,\n    }\n}\n\nfn main() {\n    let e = Eight { h: Some(-4) }\n}\n";
    let rust = rust_for(source, &[("vs", &surface_dir())]);
    assert!(
        rust.contains("-4_i32"),
        "the imported crate struct decides; got:\n{rust}"
    );
    assert!(!rust.contains("-4_i64"), "got:\n{rust}");
}

/// Two crates declaring `Point` with different field types each keep their own: the literal's crate path picks the declaration.
#[test]
fn same_named_structs_of_two_crates_keep_their_own_field_types() {
    let a = surface_dir_with(&[("Point", "x", u32_t())]);
    let b = surface_dir_with(&[("Point", "x", Type::Custom("u8".to_string()))]);
    let source = "fn main() {\n    let p = a::Point { x: 5 }\n    let q = b::Point { x: 6 }\n}\n";
    let rust = rust_for(source, &[("a", &a), ("b", &b)]);
    assert!(rust.contains("5_u32"), "a::Point.x is u32; got:\n{rust}");
    assert!(rust.contains("6_u8"), "b::Point.x is u8; got:\n{rust}");
}

// ---- the real build entry (`build_project_with_config`): IR solver attached, crate found through `wj.toml` ----

/// A Rust crate as `wj build` meets it: a `path` dependency with its own `Cargo.toml` and `src/lib.rs`.
fn write_rust_crate(root: &std::path::Path, name: &str, lib_rs: &str) {
    let dir = root.join(name);
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(
        dir.join("Cargo.toml"),
        format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n"),
    )
    .unwrap();
    std::fs::write(dir.join("src/lib.rs"), lib_rs).unwrap();
}

const VS_LIB: &str = "\
pub struct Pair { pub a: u32, pub b: String }
pub struct Eight { pub a: u8, pub b: i64, pub h: Option<i32> }
pub fn two_make(x: u32, y: u32) -> Pair { Pair { a: x, b: y.to_string() } }
pub fn make_pair(a: u32, b: &str) -> Pair { Pair { a, b: b.to_string() } }
pub fn nest(p: Pair, n: u32) -> Pair { Pair { a: p.a + n, b: p.b } }
";

const VS_SURFACE: &str = "\
pub struct Pair {
    a: u32,
    b: string,
}

pub struct Eight {
    a: u8,
    b: i64,
    h: Option<i32>,
}

pub fn two_make(x: u32, y: u32) -> Pair
pub fn make_pair(a: u32, b: &str) -> Pair
pub fn nest(p: Pair, n: u32) -> Pair
";

/// Lay out `app` (depending on the given crates, each with `src/lib.rs` and the surface `rust/<crate>.wji`) with
/// `main_wj` as `src/main.wj`, build it with the compiler's real entry, and return the build's result and its Rust.
fn build_app(
    crates: &[(&str, &str, &str)],
    main_wj: &str,
) -> (anyhow::Result<()>, String, tempfile::TempDir) {
    let tmp = tempfile::tempdir().unwrap();
    let app = tmp.path().join("app");
    std::fs::create_dir_all(app.join("src")).unwrap();
    std::fs::create_dir_all(app.join("rust")).unwrap();
    let mut deps = String::new();
    for (name, lib_rs, surface) in crates {
        write_rust_crate(tmp.path(), name, lib_rs);
        std::fs::write(app.join("rust").join(format!("{name}.wji")), surface).unwrap();
        deps.push_str(&format!("{name} = {{ path = \"../{name}\" }}\n"));
    }
    std::fs::write(
        app.join("wj.toml"),
        format!("[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n[dependencies]\n{deps}"),
    )
    .unwrap();
    std::fs::write(app.join("src/main.wj"), main_wj).unwrap();
    let out = app.join("out");
    let built = windjammer::build_project_with_config(
        &app.join("src/main.wj"),
        &out,
        CompilationTarget::Rust,
        false,
        false,
        &[],
        &windjammer::compiler_config::CompilerConfig::default(),
    );
    let mut rust = String::new();
    let mut stack = vec![out];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") {
                rust.push_str(&std::fs::read_to_string(&path).unwrap_or_default());
            }
        }
    }
    (built, rust, tmp)
}

/// The integration program's shape on `wj build`: `use vs::*`, qualified calls with `u32` formals and a crate struct
/// literal. The crate's surface is its declaration, so it is the metadata the build reads, not the crate's `lib.rs`
/// read back (which types `u32` formals as `uint`, `_u64` literals, and declares no value structs).
#[test]
fn the_build_types_crate_call_and_struct_literals_from_the_surface() {
    let main = "use vs::*\n\nfn main() {\n    let u = vs::two_make(9, 4)\n    let m = vs::make_pair(3, \"x\")\n    let n = vs::nest(m, 2)\n    let e = Eight { a: 255, b: 7, h: Some(-4) }\n}\n";
    let (built, rust, _tmp) = build_app(&[("vs", VS_LIB, VS_SURFACE)], main);
    built.expect("the program builds");
    for want in [
        "9_u32",
        "4_u32",
        "3_u32",
        "2_u32",
        "255_u8",
        "7_i64",
        "Some(-4_i32)",
    ] {
        assert!(
            rust.contains(want),
            "`{want}`: the surface declares the width; got:\n{rust}"
        );
    }
    assert!(
        !rust.contains("9_u64") && !rust.contains("4_u64"),
        "no literal is read as `uint` from the crate's `lib.rs`; got:\n{rust}"
    );
}

/// `use vs::*` with a bare `Eight { .. }` names the crate's struct, which the glob brings in by the crate's declared
/// struct list; a project module's own `Eight` (other field types) is not in scope and decides nothing.
#[test]
fn a_glob_imported_crate_struct_is_not_taken_from_a_project_module_of_the_same_name() {
    let main = "use vs::*\n\nmod foo {\n    pub struct Eight {\n        pub h: Option<i64>,\n        pub b: u8,\n    }\n}\n\nfn main() {\n    let e = Eight { a: 255, b: 7, h: Some(-4) }\n}\n";
    let (built, rust, _tmp) = build_app(&[("vs", VS_LIB, VS_SURFACE)], main);
    built.expect("the program builds");
    assert!(
        rust.contains("7_i64") && rust.contains("Some(-4_i32)"),
        "vs::Eight decides; got:\n{rust}"
    );
    assert!(
        !rust.contains("7_u8") && !rust.contains("-4_i64"),
        "foo::Eight decides nothing; got:\n{rust}"
    );
}

/// A second crate that declares its own `Eight`, with other field types than vs's.
const WS_LIB: &str = "pub struct Eight { pub a: u16, pub b: u8, pub h: Option<i64> }\n";
const WS_SURFACE: &str = "pub struct Eight {\n    a: u16,\n    b: u8,\n    h: Option<i64>,\n}\n";

/// Two crates whose globs both bring in an `Eight`: a bare `Eight { .. }` could be either, so the build refuses it.
#[test]
fn a_struct_two_crate_globs_bring_in_stops_the_build() {
    let main =
        "use vs::*\nuse ws::*\n\nfn main() {\n    let e = Eight { a: 1, b: 2, h: Some(-4) }\n}\n";
    let (built, rust, _tmp) = build_app(
        &[("vs", VS_LIB, VS_SURFACE), ("ws", WS_LIB, WS_SURFACE)],
        main,
    );
    let err = built.expect_err("an ambiguous struct literal is refused");
    assert!(
        format!("{err:#}").contains("type inference failed"),
        "refused by the numeric pass: {err:#}; Rust so far:\n{rust}"
    );
}

/// Two crates both declare `Eight`; the file imports one by name and globs the other. The real build (solver first,
/// then the per-scope inference) types the literal from the crate the file names, in either order of the two `use`s.
#[test]
fn the_build_takes_a_shared_struct_name_from_the_crate_the_file_imports_by_name() {
    let crates = [("vs", VS_LIB, VS_SURFACE), ("ws", WS_LIB, WS_SURFACE)];
    let body = "fn main() {\n    let e = Eight { a: 1, b: 2, h: Some(-4) }\n}\n";
    for (imports, want, not) in [
        (
            "use vs::Eight\nuse ws::*\n",
            ["1_u8", "2_i64", "Some(-4_i32)"],
            ["1_u16", "2_u8", "Some(-4_i64)"],
        ),
        (
            "use ws::Eight\nuse vs::*\n",
            ["1_u16", "2_u8", "Some(-4_i64)"],
            ["1_u8", "2_i64", "Some(-4_i32)"],
        ),
    ] {
        let (built, rust, _tmp) = build_app(&crates, &format!("{imports}\n{body}"));
        built.unwrap_or_else(|e| panic!("{imports}: the program builds: {e:#}"));
        for w in want {
            assert!(
                rust.contains(w),
                "{imports}: `{w}`, the named crate's width; got:\n{rust}"
            );
        }
        for n in not {
            assert!(
                !rust.contains(n),
                "{imports}: `{n}` is the other crate's width; got:\n{rust}"
            );
        }
    }
}

// ---- glob imports of crate structs, by Rust's rules (IntInference) ----

/// The errors IntInference reports for `source` with the given crates.
fn inference_errors(source: &str, crates: &[(&str, &tempfile::TempDir)]) -> Vec<String> {
    let tokens = lexer::Lexer::new(source).tokenize_with_locations();
    let program =
        parser::Parser::new_with_source(tokens, "main.wj".to_string(), source.to_string())
            .parse()
            .expect("parse");
    let mut int_inference = type_inference::IntInference::new();
    int_inference.set_external_crate_metadata_paths(
        &crates
            .iter()
            .map(|(k, d)| ((*k).to_string(), d.path().to_path_buf()))
            .collect::<HashMap<_, _>>(),
    );
    int_inference.infer_program(&program);
    int_inference.errors
}

#[test]
fn a_bare_struct_two_crate_globs_bring_in_is_ambiguous() {
    let vs = surface_dir_with(&[("Eight", "h", Type::Option(Box::new(i32_t())))]);
    let ws = surface_dir_with(&[(
        "Eight",
        "h",
        Type::Option(Box::new(Type::Custom("i64".into()))),
    )]);
    let crates = [("vs", &vs), ("ws", &ws)];
    let body = "fn main() {\n    let e = Eight { h: Some(-4) }\n}\n";

    let errors = inference_errors(&format!("use vs::*\nuse ws::*\n\n{body}"), &crates);
    assert!(
        errors.iter().any(|e| e.contains("`Eight` is ambiguous")
            && e.contains("vs::Eight")
            && e.contains("ws::Eight")),
        "both candidates are named: {errors:#?}"
    );

    // Imported by name, or declared by the file, the name is no longer ambiguous (Rust's precedence over globs).
    let named = inference_errors(
        &format!("use vs::*\nuse ws::*\nuse vs::Eight\n\n{body}"),
        &crates,
    );
    assert!(named.is_empty(), "{named:#?}");
    let declared = inference_errors(
        &format!("use vs::*\nuse ws::*\n\nstruct Eight {{\n    h: Option<i32>,\n}}\n\n{body}"),
        &crates,
    );
    assert!(declared.is_empty(), "{declared:#?}");
}

/// A name imported by name wins over a glob whichever comes first: `use vs::Eight` then `use ws::*` keeps vs's.
#[test]
fn a_named_import_beats_a_later_glob() {
    let vs = surface_dir_with(&[("Eight", "h", Type::Option(Box::new(i32_t())))]);
    let ws = surface_dir_with(&[(
        "Eight",
        "h",
        Type::Option(Box::new(Type::Custom("u8".into()))),
    )]);
    let source = "use vs::Eight\nuse ws::*\n\nfn main() {\n    let e = Eight { h: Some(4) }\n}\n";
    let rust = rust_for(source, &[("vs", &vs), ("ws", &ws)]);
    assert!(rust.contains("4_i32"), "vs::Eight decides; got:\n{rust}");
    assert!(!rust.contains("4_u8"), "got:\n{rust}");
}

/// Each inline module is its own import scope: a glob inside `mod m` binds `Eight` in `m` only, so a root literal
/// under the root's single glob is not ambiguous, and each literal takes its own scope's crate.
#[test]
fn a_glob_inside_an_inline_module_binds_in_that_module_only() {
    let vs = surface_dir_with(&[("Eight", "h", Type::Option(Box::new(i32_t())))]);
    let ws = surface_dir_with(&[(
        "Eight",
        "h",
        Type::Option(Box::new(Type::Custom("i64".into()))),
    )]);
    let crates = [("vs", &vs), ("ws", &ws)];
    let source = "use vs::*\n\nmod m {\n    use ws::*\n\n    pub fn f() {\n        let e = Eight { h: Some(-5) }\n    }\n}\n\nfn main() {\n    let e = Eight { h: Some(-4) }\n}\n";
    let errors = inference_errors(source, &crates);
    assert!(errors.is_empty(), "no scope sees two globs: {errors:#?}");
    let rust = rust_for(source, &crates);
    assert!(
        rust.contains("-4_i32"),
        "the root's glob (vs) decides the root literal; got:\n{rust}"
    );
    assert!(
        rust.contains("-5_i64"),
        "m's glob (ws) decides m's literal; got:\n{rust}"
    );
}

/// A name imported by name inside `mod m` does not shadow the root's glob: the root literal is still vs's.
#[test]
fn a_named_import_inside_an_inline_module_does_not_shadow_the_root_glob() {
    let vs = surface_dir_with(&[("Eight", "h", Type::Option(Box::new(i32_t())))]);
    let ws = surface_dir_with(&[(
        "Eight",
        "h",
        Type::Option(Box::new(Type::Custom("i64".into()))),
    )]);
    let crates = [("vs", &vs), ("ws", &ws)];
    let source = "use vs::*\n\nmod m {\n    use ws::Eight\n}\n\nfn main() {\n    let e = Eight { h: Some(-4) }\n}\n";
    let rust = rust_for(source, &crates);
    assert!(
        rust.contains("-4_i32"),
        "the root's glob (vs) decides; got:\n{rust}"
    );
    assert!(
        !rust.contains("-4_i64"),
        "m's import decides nothing at the root; got:\n{rust}"
    );
}

// ---- reads inside an inline module that binds a struct name to another struct than the root (the solver) ----

/// The two ways an inline module binds `Eight` to another struct than the root's `use vs::*` (vs's `a: u8`): it
/// re-imports ws's `Eight` by name, or it declares its own. Either way its `a` is a `u16`.
const MODULE_BINDINGS: [(&str, &str); 2] = [
    ("re-imports ws::Eight", "    use ws::Eight\n"),
    (
        "declares its own Eight",
        "    pub struct Eight {\n        pub a: u16,\n        pub b: u8,\n        pub h: Option<i64>,\n    }\n",
    ),
];

/// Build `use vs::*` beside `mod m { <binding> <function> }` for each module binding, and assert the module's
/// function types its literal from the module's `Eight` (`want`, a u16), never the root's (`not`, a u8).
fn assert_module_reads_its_own_struct(function: &str, want: &str, not: &str) {
    assert_module_reads_its_own_struct_under("use vs::*", function, want, not);
}

/// Like [`assert_module_reads_its_own_struct`], with the root importing vs's `Eight` by `root_use` (a glob, or the
/// name itself: `use vs::Eight`, which the file's root import paths record and a glob does not).
fn assert_module_reads_its_own_struct_under(root_use: &str, function: &str, want: &str, not: &str) {
    let crates = [("vs", VS_LIB, VS_SURFACE), ("ws", WS_LIB, WS_SURFACE)];
    for (binding, items) in MODULE_BINDINGS {
        let main = format!(
            "{root_use}\n\nmod m {{\n{items}\n{function}\n}}\n\nfn main() {{\n    let e = Eight {{ a: 1, b: 2, h: Some(-4) }}\n}}\n"
        );
        let (built, rust, _tmp) = build_app(&crates, &main);
        built.unwrap_or_else(|e| panic!("{binding}: the program builds: {e:#}"));
        assert!(
            rust.contains(want),
            "{binding}: `{want}`, the width of m's Eight; got:\n{rust}"
        );
        assert!(
            !rust.contains(not),
            "{binding}: `{not}` is the root's Eight; got:\n{rust}"
        );
        assert!(
            rust.contains("1_u8"),
            "{binding}: the root literal keeps vs's Eight; got:\n{rust}"
        );
    }
}

/// A field read of a parameter (`e.a` with `e: Eight`): the declared type of m's `Eight.a`.
#[test]
fn a_field_read_inside_a_module_takes_the_modules_struct() {
    assert_module_reads_its_own_struct(
        "    pub fn f(e: Eight) -> u16 {\n        e.a + 41\n    }\n",
        "41_u16",
        "41_u8",
    );
}

/// A method on a field (`e.a.max(43)`): the receiver's type is m's `Eight.a`, so the argument is a u16.
#[test]
fn a_method_receiver_inside_a_module_takes_the_modules_struct() {
    assert_module_reads_its_own_struct(
        "    pub fn g(e: Eight) -> u16 {\n        e.a.max(43)\n    }\n",
        "43_u16",
        "43_u8",
    );
}

/// A method on a parameter's field under a named root import (`use vs::Eight`): m's own `Eight` (or its own import)
/// is the receiver's struct, never the root's named import.
#[test]
fn a_method_receiver_inside_a_module_beats_a_named_root_import() {
    assert_module_reads_its_own_struct_under(
        "use vs::Eight",
        "    pub fn g(e: Eight) -> u16 {\n        e.a.max(47)\n    }\n",
        "47_u16",
        "47_u8",
    );
}

/// A method on a field where the root imports no `Eight` at all: the module's binding alone types the receiver.
#[test]
fn a_method_receiver_inside_a_module_with_no_root_import_takes_the_modules_struct() {
    let crates = [("vs", VS_LIB, VS_SURFACE), ("ws", WS_LIB, WS_SURFACE)];
    for (binding, items) in MODULE_BINDINGS {
        let main = format!(
            "mod m {{\n{items}\n    pub fn g(e: Eight) -> u16 {{\n        e.a.max(49)\n    }}\n}}\n\nfn main() {{\n}}\n"
        );
        let (built, rust, _tmp) = build_app(&crates, &main);
        built.unwrap_or_else(|e| panic!("{binding}: the program builds: {e:#}"));
        assert!(
            rust.contains("49_u16"),
            "{binding}: `49_u16`, the width of m's Eight; got:\n{rust}"
        );
        assert!(
            !rust.contains("49_u8"),
            "{binding}: no root Eight is in scope; got:\n{rust}"
        );
    }
}

/// A field read of a loop element (`for e in es` with `es: Vec<Eight>`): the element's declared struct is m's.
#[test]
fn a_loop_elements_field_inside_a_module_takes_the_modules_struct() {
    assert_module_reads_its_own_struct(
        "    pub fn h(es: Vec<Eight>) -> u16 {\n        let mut t = 0\n        for e in es {\n            t = e.a + 44\n        }\n        t\n    }\n",
        "44_u16",
        "44_u8",
    );
}

/// A root that imports vs's `Eight` by name (`use vs::Eight`, not a glob) is still out of scope inside `m`: a loop
/// element's field read there takes m's `Eight`, never the root's named import.
#[test]
fn a_loop_elements_field_inside_a_module_beats_a_named_root_import() {
    assert_module_reads_its_own_struct_under(
        "use vs::Eight",
        "    pub fn h(es: Vec<Eight>) -> u16 {\n        let mut t = 0\n        for e in es {\n            t = e.a + 44\n        }\n        t\n    }\n",
        "44_u16",
        "44_u8",
    );
}

/// A method on a loop element's field under a named root import: the receiver is m's `Eight.a`, a u16.
#[test]
fn a_method_on_a_loop_elements_field_inside_a_module_beats_a_named_root_import() {
    assert_module_reads_its_own_struct_under(
        "use vs::Eight",
        "    pub fn j(es: Vec<Eight>) -> u16 {\n        let mut t = 0\n        for e in es {\n            t = e.a.max(46)\n        }\n        t\n    }\n",
        "46_u16",
        "46_u8",
    );
}

/// The literal's width comes from the field alone: the function returns a `bool`, so only m's `Eight.a` can make
/// the comparison's literal a u16 (under a named root import, and under the root glob).
#[test]
fn a_comparison_literal_inside_a_module_takes_its_width_from_the_modules_field() {
    let function = "    pub fn any_big(es: Vec<Eight>) -> bool {\n        for e in es {\n            if e.a > 48 {\n                return true\n            }\n        }\n        false\n    }\n";
    assert_module_reads_its_own_struct_under("use vs::Eight", function, "48_u16", "48_u8");
    assert_module_reads_its_own_struct_under("use vs::*", function, "48_u16", "48_u8");
}

/// A struct literal inside the module: m's `Eight`, while the root's literal keeps vs's.
#[test]
fn a_struct_literal_inside_a_module_takes_the_modules_struct() {
    assert_module_reads_its_own_struct(
        "    pub fn k() -> Eight {\n        Eight { a: 45, b: 6, h: Some(-7) }\n    }\n",
        "45_u16",
        "45_u8",
    );
}

/// The bare-name table read where no file's imports are known: a struct one crate declares (or two declare with the
/// same fields, a re-export) has an entry; one two crates declare with different fields has none, never a merge.
#[test]
fn the_bare_crate_struct_table_drops_a_name_two_crates_declare_differently() {
    let vs = surface_dir_with(&[
        ("Eight", "h", Type::Option(Box::new(i32_t()))),
        ("Shared", "a", u32_t()),
    ]);
    let ws = surface_dir_with(&[
        (
            "Eight",
            "h",
            Type::Option(Box::new(Type::Custom("i64".into()))),
        ),
        ("Shared", "a", u32_t()),
    ]);
    let paths: HashMap<String, std::path::PathBuf> = [("vs", &vs), ("ws", &ws)]
        .iter()
        .map(|(k, d)| ((*k).to_string(), d.path().to_path_buf()))
        .collect();
    let merged = windjammer::metadata::load_merged_external_struct_fields(&paths, None);
    assert!(!merged.contains_key("Eight"), "{merged:#?}");
    assert!(merged.contains_key("Shared"), "{merged:#?}");
}
