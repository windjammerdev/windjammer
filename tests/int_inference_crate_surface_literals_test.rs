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
