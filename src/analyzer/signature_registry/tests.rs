//! Unit tests for signature registration, merging and runtime lookups.

use super::{FunctionSignature, OwnershipMode, SignatureRegistry};
use crate::parser::Type;

#[test]
fn merge_keeps_converged_static_text_borrow_over_caller_owned_stub() {
    let converged = FunctionSignature {
        name: "Squad::new".into(),
        param_types: vec![Type::String, Type::String],
        formal_param_types: vec![Type::String, Type::String],
        param_ownership: vec![OwnershipMode::Borrowed, OwnershipMode::Borrowed],
        return_type: Some(Type::Custom("Squad".into())),
        return_ownership: OwnershipMode::Owned,
        has_self_receiver: false,
        is_extern: false,
        emitted_rust_ref_params: None,
        string_ref_string_formal_params: None,
        field_extract_params: None,
        forwarding_borrow_params: None,
    };
    let caller_stub = FunctionSignature {
        name: "Squad::new".into(),
        param_types: vec![Type::String, Type::String],
        formal_param_types: vec![Type::String, Type::String],
        param_ownership: vec![OwnershipMode::Owned, OwnershipMode::Owned],
        return_type: Some(Type::Custom("Squad".into())),
        return_ownership: OwnershipMode::Owned,
        has_self_receiver: false,
        is_extern: false,
        emitted_rust_ref_params: None,
        string_ref_string_formal_params: None,
        field_extract_params: None,
        forwarding_borrow_params: None,
    };

    let mut global = SignatureRegistry::new();
    global
        .signatures
        .insert("Squad::new".into(), converged.clone());

    global.merge(&{
        let mut caller = SignatureRegistry::new();
        caller.signatures.insert("Squad::new".into(), caller_stub);
        caller
    });

    let stored = global.get_signature("Squad::new").expect("Squad::new");
    assert_eq!(
        stored.param_ownership,
        vec![OwnershipMode::Borrowed, OwnershipMode::Borrowed],
        "caller owned stub must not overwrite body-converged borrows"
    );
}

#[test]
fn merge_layered_fallback_keeps_mixed_owned_over_importer_stub() {
    let mixed = FunctionSignature {
        name: "require_nonempty".into(),
        param_types: vec![
            Type::Reference(Box::new(Type::Custom("str".into()))),
            Type::String,
        ],
        formal_param_types: vec![
            Type::Reference(Box::new(Type::Custom("str".into()))),
            Type::String,
        ],
        param_ownership: vec![OwnershipMode::Borrowed, OwnershipMode::Owned],
        return_type: Some(Type::Result(Box::new(Type::String), Box::new(Type::String))),
        return_ownership: OwnershipMode::Owned,
        has_self_receiver: false,
        is_extern: false,
        emitted_rust_ref_params: Some(vec![true, false]),
        string_ref_string_formal_params: None,
        field_extract_params: None,
        forwarding_borrow_params: None,
    };
    let stub = FunctionSignature {
        name: "require_nonempty".into(),
        param_types: vec![
            Type::Reference(Box::new(Type::Custom("str".into()))),
            Type::Reference(Box::new(Type::String)),
        ],
        formal_param_types: vec![Type::String, Type::String],
        param_ownership: vec![OwnershipMode::Borrowed, OwnershipMode::Borrowed],
        return_type: Some(Type::Result(Box::new(Type::String), Box::new(Type::String))),
        return_ownership: OwnershipMode::Owned,
        has_self_receiver: false,
        is_extern: false,
        emitted_rust_ref_params: Some(vec![true, true]),
        string_ref_string_formal_params: None,
        field_extract_params: None,
        forwarding_borrow_params: None,
    };

    let mut global = SignatureRegistry::empty();
    global.signatures.insert("require_nonempty".into(), mixed);
    let mut local = SignatureRegistry::layered(std::sync::Arc::new(global));
    local.merge(&{
        let mut incoming = SignatureRegistry::empty();
        incoming.signatures.insert("require_nonempty".into(), stub);
        incoming
    });

    let stored = local
        .get_signature("require_nonempty")
        .expect("require_nonempty");
    assert_eq!(
        stored.param_ownership,
        vec![OwnershipMode::Borrowed, OwnershipMode::Owned],
        "layered merge must not overlay importer [true,true] over fallback mixed formals"
    );
    assert!(
        !local.signatures.contains_key("require_nonempty"),
        "the merge must not add a local entry over the fallback"
    );
}

#[test]
fn test_runtime_subprocess_spawn_scanned_as_borrowed() {
    let reg = SignatureRegistry::new();
    let sig = reg
        .get_signature("subprocess::spawn")
        .expect("subprocess::spawn must be in stdlib baseline");
    assert!(
        sig.param_ownership.len() >= 2,
        "expected program + args params, got {:?}",
        sig.param_ownership
    );
    assert_eq!(sig.param_ownership[1], OwnershipMode::Borrowed);
    assert!(
        crate::codegen::rust::stdlib_method_traits::runtime_wj_owned_rust_borrowed_param(sig, 1)
    );
}

#[test]
fn test_runtime_json_get_scanned_as_borrowed() {
    let reg = SignatureRegistry::new();
    let sig = reg
        .get_signature("json::get")
        .expect("json::get must be in stdlib baseline");
    assert!(
        !sig.param_ownership.is_empty(),
        "expected value param, got {:?}",
        sig.param_ownership
    );
    assert_eq!(sig.param_ownership[0], OwnershipMode::Borrowed);
    assert!(
        crate::codegen::rust::stdlib_method_traits::runtime_wj_owned_rust_borrowed_param(sig, 0)
    );
}

#[test]
fn test_runtime_json_is_array_and_len_scanned_as_borrowed() {
    let reg = SignatureRegistry::new();
    for key in ["json::is_array", "json::len", "json::get_index"] {
        let sig = reg
            .get_signature(key)
            .unwrap_or_else(|| panic!("{key} must be in stdlib baseline"));
        assert_eq!(
            sig.param_ownership.first().copied(),
            Some(OwnershipMode::Borrowed),
            "{key} value param must be Borrowed, got {:?}",
            sig.param_ownership
        );
        assert!(
            crate::codegen::rust::stdlib_method_traits::runtime_wj_owned_rust_borrowed_param(
                sig, 0
            ),
            "{key} must need runtime auto-borrow"
        );
    }
}

#[test]
fn test_analyzed_json_is_array_keeps_runtime_borrow_despite_wj_owned_stub() {
    use crate::analyzer::Analyzer;
    use crate::lexer::Lexer;
    use crate::parser::Parser;

    // WJ `std/json.wj` declares `is_array(value: Value)` owned; runtime takes `&Value`.
    let source = r#"
use std::json

pub fn array_len(text: string) -> int {
match json.parse(text) {
    Ok(root) => {
        if json.is_array(root) {
            json.len(root)
        } else {
            0
        }
    },
    Err(_) => 0,
}
}
"#;
    let mut lexer = Lexer::new(source);
    let tokens = lexer.tokenize_with_locations();
    let mut parser = Parser::new(tokens);
    let program = parser.parse().unwrap();
    let mut analyzer = Analyzer::new();
    let (_, registry, _) = analyzer.analyze_program(&program).unwrap();
    for key in ["json::is_array", "json::len"] {
        let sig = registry
            .get_signature(key)
            .unwrap_or_else(|| panic!("{key}"));
        assert!(
            crate::codegen::rust::stdlib_method_traits::runtime_std_param_needs_auto_borrow_resolved(
                &registry,
                key,
                Some(sig),
                0,
            ),
            "{key}: WJ owned stub must not block runtime &Value borrow; ownership={:?} emitted_ref={:?}",
            sig.param_ownership,
            sig.emitted_rust_ref_params
        );
    }
}

#[test]
fn test_analyzed_json_get_keeps_runtime_borrow() {
    use crate::analyzer::Analyzer;
    use crate::lexer::Lexer;
    use crate::parser::Parser;

    let source = r#"
use std::json

pub fn parse_field(line: string) -> string {
match json::parse(line) {
    Ok(v) => {
        if let Some(f) = json::get(v, "field") {
            return ""
        }
        return ""
    }
    Err(_) => return ""
}
}
"#;
    let mut lexer = Lexer::new(source);
    let tokens = lexer.tokenize_with_locations();
    let mut parser = Parser::new(tokens);
    let program = parser.parse().unwrap();
    let mut analyzer = Analyzer::new();
    let (_, registry, _) = analyzer.analyze_program(&program).unwrap();
    let sig = registry.get_signature("json::get").expect("json::get");
    assert!(
        crate::codegen::rust::stdlib_method_traits::runtime_std_param_needs_auto_borrow_resolved(
            &registry,
            "json::get",
            Some(sig),
            0,
        ),
        "value param should need runtime auto-borrow, ownership={:?}",
        sig.param_ownership
    );
    assert!(
        crate::codegen::rust::stdlib_method_traits::runtime_std_param_needs_auto_borrow_resolved(
            &registry,
            "json::get",
            None,
            0,
        ),
        "registry-only lookup must still detect runtime borrow for json::get value",
    );
}

#[test]
fn test_analyzed_subprocess_use_keeps_runtime_borrow_for_spawn() {
    use crate::analyzer::Analyzer;
    use crate::lexer::Lexer;
    use crate::parser::Parser;

    let source = r#"
use std::subprocess

fn test_echo() {
    let args = vec!["hello".to_string()]
    subprocess::spawn("echo", args)
}
"#;
    let mut lexer = Lexer::new(source);
    let tokens = lexer.tokenize_with_locations();
    let mut parser = Parser::new(tokens);
    let program = parser.parse().unwrap();
    let mut analyzer = Analyzer::new();
    let (_, registry, _) = analyzer.analyze_program(&program).unwrap();
    let sig = registry
        .get_signature("subprocess::spawn")
        .expect("subprocess::spawn");
    assert!(
        crate::codegen::rust::stdlib_method_traits::runtime_std_param_needs_auto_borrow_resolved(
            &registry,
            "subprocess::spawn",
            Some(sig),
            1,
        ),
        "args param should need runtime auto-borrow, ownership={:?}",
        sig.param_ownership
    );
    assert!(
        crate::codegen::rust::stdlib_method_traits::runtime_std_param_needs_auto_borrow_resolved(
            &registry,
            "subprocess::spawn",
            None,
            1,
        ),
        "registry-only lookup must still detect runtime borrow for spawn args",
    );
}

#[test]
fn find_method_on_windjammer_string_receiver_resolves_string_stdlib_meta() {
    let reg = SignatureRegistry::new();
    let sig = reg
        .find_method_on_receiver_type("string", "find", 1)
        .expect("string receiver must resolve String::find from stdlib_meta");
    assert!(
        crate::codegen::rust::stdlib_method_traits::method_arg_expects_rust_str_ref_from_sig(
            sig, 0,
        ),
        "find pattern arg must be &str in registry"
    );
}

#[test]
fn resolve_runtime_emit_method_name_maps_random_range_to_int_range() {
    let reg = SignatureRegistry::stdlib();
    assert_eq!(
        reg.resolve_runtime_emit_method_name("random::range")
            .as_deref(),
        Some("int_range"),
        "WJ random::range stub must codegen to scanned int_range"
    );
}

#[test]
fn resolve_runtime_emit_method_name_maps_dir_entry_name_to_file_name() {
    let reg = SignatureRegistry::stdlib();
    assert_eq!(
        reg.resolve_runtime_emit_method_name("DirEntry::name")
            .as_deref(),
        Some("file_name"),
        "WJ fs DirEntry::name stub must codegen to runtime file_name()"
    );
}

#[test]
fn strings_len_stdlib_signature_is_borrowed() {
    let reg = SignatureRegistry::stdlib();
    let sig = reg
        .get_signature("strings::len")
        .expect("strings::len must be registered");
    assert_eq!(
        sig.param_ownership,
        vec![OwnershipMode::Borrowed],
        "runtime AsRef<str> must win over WJ owned stub, got {:?}",
        sig.param_ownership
    );
}

#[test]
fn restore_runtime_strings_beats_reference_string_haystack() {
    // P3.524: multipass aliases + analyze wrap WJ stubs as Reference(String)+Borrowed
    // so Owned→Borrowed restore never fires — still must restore Reference(str).
    let mut local = SignatureRegistry::layered(std::sync::Arc::new(SignatureRegistry::new()));
    local.add_function(
        "strings::substring".into(),
        FunctionSignature {
            name: "substring".into(),
            param_types: vec![
                Type::Reference(Box::new(Type::String)),
                Type::Custom("usize".into()),
                Type::Custom("usize".into()),
            ],
            formal_param_types: vec![
                Type::String,
                Type::Custom("usize".into()),
                Type::Custom("usize".into()),
            ],
            param_ownership: vec![
                OwnershipMode::Borrowed,
                OwnershipMode::Owned,
                OwnershipMode::Owned,
            ],
            return_type: Some(Type::String),
            return_ownership: OwnershipMode::Owned,
            has_self_receiver: false,
            is_extern: false,
            emitted_rust_ref_params: None,
            string_ref_string_formal_params: None,
            field_extract_params: None,
            forwarding_borrow_params: None,
        },
    );
    local.restore_runtime_borrowed_strings_signatures();
    let sig = local
        .get_signature("strings::substring")
        .expect("strings::substring");
    assert!(
        matches!(
            sig.param_types.first(),
            Some(Type::Reference(inner)) if matches!(&**inner, Type::Custom(n) if n == "str")
        ),
        "restore must reinstate runtime AsRef/&str haystack, got {:?}",
        sig.param_types.first()
    );
}

#[test]
fn register_module_aliases_does_not_clobber_runtime_strings_asref() {
    let mut global = SignatureRegistry::layered(std::sync::Arc::new(SignatureRegistry::new()));
    let mut stubs = SignatureRegistry::empty();
    stubs.add_function(
        "substring".into(),
        FunctionSignature {
            name: "substring".into(),
            param_types: vec![
                Type::String,
                Type::Custom("usize".into()),
                Type::Custom("usize".into()),
            ],
            formal_param_types: vec![
                Type::String,
                Type::Custom("usize".into()),
                Type::Custom("usize".into()),
            ],
            param_ownership: vec![
                OwnershipMode::Owned,
                OwnershipMode::Owned,
                OwnershipMode::Owned,
            ],
            return_type: Some(Type::String),
            return_ownership: OwnershipMode::Owned,
            has_self_receiver: false,
            is_extern: false,
            emitted_rust_ref_params: None,
            string_ref_string_formal_params: None,
            field_extract_params: None,
            forwarding_borrow_params: None,
        },
    );
    // Ensure runtime signature is visible before alias merge.
    let before = global
        .get_signature("strings::substring")
        .expect("runtime strings::substring")
        .param_types
        .first()
        .cloned();
    global.register_module_aliases(&stubs, "strings", "strings");
    let after = global
        .get_signature("strings::substring")
        .expect("strings::substring after alias");
    assert_eq!(
        after.param_types.first(),
        before.as_ref(),
        "WJ owned stub alias must not clobber runtime AsRef/&str"
    );
}
