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

/// `metadata.json` as a crate surface publishes it: `fn two_make(x: u32, y: u32) -> Two` and `struct Eight { h: Option<i32> }`.
fn surface_dir() -> tempfile::TempDir {
    let mut meta = CrateMetadata::new();
    meta.structs.insert(
        "Eight".into(),
        HashMap::from([(
            "h".to_string(),
            ser(&Type::Option(Box::new(Type::Custom("i32".to_string())))),
        )]),
    );
    meta.functions.insert(
        "two_make".into(),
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
        },
    );
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("metadata.json"),
        serde_json::to_string_pretty(&meta).unwrap(),
    )
    .unwrap();
    dir
}

#[test]
fn crate_function_formals_and_struct_fields_give_literals_their_declared_width() {
    let source = "use vs\nuse vs::Eight\n\nfn main() {\n    let u = vs::two_make(9, 4)\n    let e = Eight { h: Some(-4) }\n}\n";
    let tokens = lexer::Lexer::new(source).tokenize_with_locations();
    let program =
        parser::Parser::new_with_source(tokens, "main.wj".to_string(), source.to_string())
            .parse()
            .expect("parse");

    let dir = surface_dir();
    let mut int_inference = type_inference::IntInference::new();
    int_inference.set_external_crate_metadata_paths(&HashMap::from([(
        "vs".to_string(),
        dir.path().to_path_buf(),
    )]));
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
    registry.register_crate_prefix_aliases("vs");
    let mut generator = codegen::CodeGenerator::new(registry, CompilationTarget::Rust);
    generator.set_int_inference(int_inference);
    let rust = generator.generate_program(&program, &analyzed);

    assert!(
        rust.contains("9_u32") && rust.contains("4_u32"),
        "a u32 formal of the crate's function types its literals; got:\n{rust}"
    );
    assert!(
        rust.contains("-4_i32"),
        "an Option<i32> field of the crate's struct types `Some(-4)`; got:\n{rust}"
    );
}
