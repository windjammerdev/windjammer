//! Signatures written by hand, for functions whose contract the scan of the runtime sources does not give. The parent
//! module decides when each one is registered.

use super::{FunctionSignature, OwnershipMode, Type};

pub(super) fn mpsc_channel_boundary_signature(name: &str) -> FunctionSignature {
    FunctionSignature {
        name: name.to_string(),
        param_types: vec![],
        formal_param_types: vec![],
        param_ownership: vec![],
        return_type: None,
        return_ownership: OwnershipMode::Owned,
        has_self_receiver: false,
        is_extern: false,
        emitted_rust_ref_params: None,
        string_ref_string_formal_params: None,
        field_extract_params: None,
        forwarding_borrow_params: None,
    }
}

pub(super) fn mpsc_sync_channel_boundary_signature(name: &str) -> FunctionSignature {
    FunctionSignature {
        name: name.to_string(),
        param_types: vec![Type::Custom("usize".into())],
        formal_param_types: vec![Type::Custom("usize".into())],
        param_ownership: vec![OwnershipMode::Owned],
        return_type: None,
        return_ownership: OwnershipMode::Owned,
        has_self_receiver: false,
        is_extern: false,
        emitted_rust_ref_params: Some(vec![false]),
        string_ref_string_formal_params: None,
        field_extract_params: None,
        forwarding_borrow_params: None,
    }
}

pub(super) fn thread_spawn_boundary_signature(name: &str) -> FunctionSignature {
    FunctionSignature {
        name: name.to_string(),
        param_types: vec![Type::Custom("FnOnce".into())],
        formal_param_types: vec![Type::Custom("FnOnce".into())],
        param_ownership: vec![OwnershipMode::Owned],
        return_type: Some(Type::Custom("JoinHandle".into())),
        return_ownership: OwnershipMode::Owned,
        has_self_receiver: false,
        is_extern: false,
        emitted_rust_ref_params: Some(vec![false]),
        string_ref_string_formal_params: None,
        field_extract_params: None,
        forwarding_borrow_params: None,
    }
}

/// Runtime `json::to_string` / `to_string_pretty`: owned `T: Serialize` (not `&mut T`).
pub(super) fn json_serialize_owned_value_boundary_signature(name: &str) -> FunctionSignature {
    FunctionSignature {
        name: name.to_string(),
        param_types: vec![Type::Custom("T".into())],
        formal_param_types: vec![Type::Custom("T".into())],
        param_ownership: vec![OwnershipMode::Owned],
        return_type: Some(Type::Result(Box::new(Type::String), Box::new(Type::String))),
        return_ownership: OwnershipMode::Owned,
        has_self_receiver: false,
        is_extern: false,
        emitted_rust_ref_params: Some(vec![false]),
        string_ref_string_formal_params: None,
        field_extract_params: None,
        forwarding_borrow_params: None,
    }
}

/// Runtime `contains` / `starts_with` / `ends_with`: `S: AsRef<str>` + needle `&str`.
pub(super) fn strings_asref_haystack_str_needle_signature(name: &str) -> FunctionSignature {
    let str_ref = Type::Reference(Box::new(Type::Custom("str".into())));
    FunctionSignature {
        name: name.to_string(),
        param_types: vec![str_ref.clone(), str_ref],
        // Empty formals match runtime-scan shape (`get_fallback_signature`).
        // Filling `Type::String` made pick/safety_type treat the needle as owned
        // and emit `String::from("lit")` into `contains(..., substring: &str)`.
        formal_param_types: vec![],
        param_ownership: vec![OwnershipMode::Borrowed, OwnershipMode::Borrowed],
        return_type: Some(Type::Bool),
        return_ownership: OwnershipMode::Owned,
        has_self_receiver: false,
        is_extern: false,
        emitted_rust_ref_params: Some(vec![true, true]),
        string_ref_string_formal_params: None,
        field_extract_params: None,
        forwarding_borrow_params: None,
    }
}
