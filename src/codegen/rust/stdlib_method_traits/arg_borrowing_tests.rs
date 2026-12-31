//! Tests for call-argument borrowing queries.

use super::*;
use crate::analyzer::{FunctionSignature, OwnershipMode, SignatureRegistry};
use crate::parser::Type;

#[test]
fn string_find_and_chars_driven_by_stdlib_meta() {
    let reg = SignatureRegistry::new();
    assert!(
        reg.get_signature("String::find").is_some(),
        "stdlib_meta/string.wj.meta must load into SignatureRegistry"
    );
    assert!(method_arg_expects_rust_str_ref_qualified(
        "find",
        Some("String"),
        &reg,
        0
    ));
    assert!(method_returns_iterator_qualified(
        "chars",
        Some("String"),
        &reg
    ));
    assert!(method_yields_owned_iterator_elements_qualified(
        "chars",
        Some("String"),
        &reg
    ));
    assert!(method_returns_iterable_qualified("iter", Some("Vec"), &reg));
}

#[test]
fn mixed_demoted_method_later_owned_string_is_not_str_ref() {
    let sig = FunctionSignature {
        name: "App::handle".into(),
        param_types: vec![
            Type::Custom("App".into()),
            Type::Reference(Box::new(Type::Custom("str".into()))),
            Type::Reference(Box::new(Type::Custom("str".into()))),
            Type::Reference(Box::new(Type::Custom("str".into()))),
        ],
        formal_param_types: vec![
            Type::Custom("App".into()),
            Type::String,
            Type::String,
            Type::String,
        ],
        param_ownership: vec![
            OwnershipMode::Borrowed,
            OwnershipMode::Borrowed,
            OwnershipMode::Owned,
            OwnershipMode::Borrowed,
        ],
        return_type: Some(Type::String),
        return_ownership: OwnershipMode::Owned,
        has_self_receiver: true,
        is_extern: false,
        emitted_rust_ref_params: Some(vec![false, true, false, false]),
        string_ref_string_formal_params: None,
        field_extract_params: None,
        forwarding_borrow_params: None,
    };
    assert!(
        method_arg_expects_rust_str_ref_from_sig(&sig, 0),
        "demoted method slot is &str"
    );
    assert!(
        !method_arg_expects_rust_str_ref_from_sig(&sig, 2),
        "later owned String must not be Pattern/&str despite stale Reference(str)"
    );
}
