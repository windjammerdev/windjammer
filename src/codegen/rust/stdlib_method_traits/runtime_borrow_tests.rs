//! Tests for runtime std borrow contracts.

use super::*;
use crate::analyzer::{FunctionSignature, OwnershipMode, SignatureRegistry};
use crate::parser::Type;

#[test]
fn runtime_borrow_is_signature_driven_not_module_name() {
    let mut sig = FunctionSignature::default();
    sig.name = "graph_circuit::exists".into();
    sig.param_types = vec![Type::String];
    sig.formal_param_types = vec![Type::String];
    sig.param_ownership = vec![OwnershipMode::Borrowed];
    // Bare WJ string + analyzer Borrowed → Rust `&str` at the call site.
    assert!(runtime_wj_owned_rust_borrowed_param(&sig, 0));
    let mut reg = SignatureRegistry::empty();
    reg.add_function(sig.name.clone(), sig.clone());
    assert!(
        runtime_std_param_needs_auto_borrow_resolved(
            &reg,
            "graph_circuit::exists",
            Some(&sig),
            0
        ),
        "Borrowed WJ-owned formal must auto-borrow even when the qualifier is not a runtime std module"
    );
    let mut owned = sig.clone();
    owned.param_ownership = vec![OwnershipMode::Owned];
    assert!(!runtime_wj_owned_rust_borrowed_param(&owned, 0));
    let mut owned_reg = SignatureRegistry::empty();
    owned_reg.add_function(owned.name.clone(), owned.clone());
    assert!(!runtime_std_param_needs_auto_borrow_resolved(
        &owned_reg,
        "graph_circuit::exists",
        Some(&owned),
        0
    ));
}

#[test]
fn mut_borrowed_vec_is_not_runtime_shared_borrow() {
    // auto_mut: `fill(self, buf: Vec<f32>)` mutates → MutBorrowed/`&mut Vec`, not AsRef/`&T`.
    let mut sig = FunctionSignature::default();
    sig.name = "Filler::fill".into();
    sig.has_self_receiver = true;
    sig.param_types = vec![
        Type::Custom("Filler".into()),
        Type::Vec(Box::new(Type::Custom("f32".into()))),
    ];
    sig.formal_param_types = vec![
        Type::Custom("Filler".into()),
        Type::Vec(Box::new(Type::Custom("f32".into()))),
    ];
    sig.param_ownership = vec![OwnershipMode::MutBorrowed, OwnershipMode::MutBorrowed];
    sig.emitted_rust_ref_params = Some(vec![false, false]);
    assert!(
        !runtime_wj_owned_rust_borrowed_param(&sig, 0),
        "MutBorrowed Vec must not force shared Ref/&buf at call sites"
    );
}

#[test]
fn bare_user_get_owned_string_beats_stdlib_get_homonym_borrow() {
    use crate::parser::Type;
    // P3.254 / wj-toml: user `get(text: string, key: string)` must move, not inherit
    // stdlib/map/json `get` borrow baseline → `get(&text, …)`.
    let mut sig = FunctionSignature::default();
    sig.name = "get".into();
    sig.param_types = vec![Type::String, Type::String];
    sig.formal_param_types = vec![Type::String, Type::String];
    sig.param_ownership = vec![OwnershipMode::Owned, OwnershipMode::Owned];
    sig.emitted_rust_ref_params = Some(vec![false, false]);
    let mut reg = SignatureRegistry::empty();
    reg.add_function(sig.name.clone(), sig.clone());
    assert!(
        !runtime_std_param_needs_auto_borrow_resolved(&reg, "get", Some(&sig), 0),
        "bare user get(text: String) must not auto-borrow via stdlib get homonym"
    );
    assert!(
        !runtime_std_param_needs_auto_borrow_resolved(&reg, "get", Some(&sig), 1),
        "bare user get key: String must not auto-borrow"
    );
}

#[test]
fn bare_user_get_with_empty_formal_param_types_still_beats_stdlib_homonym() {
    use crate::parser::Type;
    // Live same-file call sites often have `param_types` only — empty
    // `formal_param_types` must not skip the P3.254 guard (that used to treat
    // empty formals as stdlib stubs and fall through to Map/json `get` borrow).
    let mut sig = FunctionSignature::default();
    sig.name = "get".into();
    sig.param_types = vec![Type::String, Type::String];
    sig.formal_param_types = vec![];
    sig.param_ownership = vec![OwnershipMode::Owned, OwnershipMode::Owned];
    sig.emitted_rust_ref_params = None;
    let mut reg = SignatureRegistry::empty();
    reg.add_function(sig.name.clone(), sig.clone());
    assert!(
        !runtime_std_param_needs_auto_borrow_resolved(&reg, "get", Some(&sig), 0),
        "empty formal_param_types + owned param_types String must still beat stdlib get"
    );
}

#[test]
fn layered_user_get_beats_stdlib_even_when_call_site_sig_is_homonym_borrow() {
    use crate::parser::Type;
    // After prefer_global swaps the call-site sig to a borrowed stdlib/global
    // homonym, the layered registry still holds the user owned `get`.
    let mut user = FunctionSignature::default();
    user.name = "get".into();
    user.param_types = vec![Type::String, Type::String];
    user.param_ownership = vec![OwnershipMode::Owned, OwnershipMode::Owned];
    let mut stale_homonym = FunctionSignature::default();
    stale_homonym.name = "get".into();
    stale_homonym.param_types = vec![
        Type::Reference(Box::new(Type::String)),
        Type::Reference(Box::new(Type::String)),
    ];
    stale_homonym.param_ownership = vec![OwnershipMode::Borrowed, OwnershipMode::Borrowed];
    stale_homonym.emitted_rust_ref_params = Some(vec![true, true]);
    let mut reg = SignatureRegistry::empty();
    reg.add_function(user.name.clone(), user);
    assert!(
        !runtime_std_param_needs_auto_borrow_resolved(&reg, "get", Some(&stale_homonym), 0),
        "layered user owned get must beat call-site borrowed homonym + stdlib baseline"
    );
}

#[test]
fn owned_string_emission_does_not_force_runtime_borrow() {
    use crate::parser::Type;
    let mut sig = FunctionSignature::default();
    sig.name = "build_html".into();
    sig.param_types = vec![Type::String, Type::String];
    sig.formal_param_types = vec![Type::String, Type::String];
    // Stale analyzer Borrowed must not beat codegen-owned `String` emission.
    sig.param_ownership = vec![OwnershipMode::Borrowed, OwnershipMode::Borrowed];
    sig.emitted_rust_ref_params = Some(vec![false, false]);
    let mut reg = SignatureRegistry::empty();
    reg.add_function(sig.name.clone(), sig.clone());
    assert!(
        !runtime_std_param_needs_auto_borrow_resolved(&reg, "build_html", Some(&sig), 0),
        "owned String emission must peel `&name`, not keep AsRef-style borrow"
    );
    // Owned + emitted false (escape_html after .replace) — same contract.
    let mut owned = sig.clone();
    owned.name = "escape_html".into();
    owned.param_ownership = vec![OwnershipMode::Owned, OwnershipMode::Owned];
    let mut stale = owned.clone();
    stale.param_ownership = vec![OwnershipMode::Borrowed, OwnershipMode::Borrowed];
    stale.emitted_rust_ref_params = None;
    let mut mixed = SignatureRegistry::empty();
    mixed.add_function(owned.name.clone(), stale);
    assert!(
        !runtime_std_param_needs_auto_borrow_resolved(&mixed, "escape_html", Some(&owned), 0),
        "defining-module owned emission must beat stale Borrowed registry stub"
    );
    assert!(
        crate::codegen::rust::signature_promotion::emitted_owned_arg_contract(&owned, 0),
        "Owned String + emitted false must be owned arg contract"
    );
}

#[test]
fn wj_owned_custom_stub_still_honors_json_runtime_borrow_baseline() {
    use crate::parser::Type;
    let mut stub = FunctionSignature::default();
    stub.name = "json::is_array".into();
    stub.param_types = vec![Type::Custom("Value".into())];
    stub.formal_param_types = vec![Type::Custom("Value".into())];
    stub.param_ownership = vec![OwnershipMode::Owned];
    stub.emitted_rust_ref_params = None;
    assert!(
        crate::codegen::rust::signature_promotion::emitted_owned_arg_contract(&stub, 0),
        "WJ Owned Custom stub claims owned emission (the multipass trap)"
    );
    let reg = SignatureRegistry::empty();
    assert!(
        runtime_std_param_needs_auto_borrow_resolved(&reg, "json::is_array", Some(&stub), 0),
        "stdlib runtime baseline must still auto-borrow despite WJ Owned Custom stub"
    );
    stub.emitted_rust_ref_params = Some(vec![false]);
    assert!(
        runtime_std_param_needs_auto_borrow_resolved(&reg, "json::is_array", Some(&stub), 0),
        "codegen-confirmed WJ stub owned emission must not beat runtime &Value baseline"
    );
    for key in ["json::len", "json::get", "json::get_index"] {
        let mut s = stub.clone();
        s.name = key.into();
        assert!(
            runtime_std_param_needs_auto_borrow_resolved(&reg, key, Some(&s), 0),
            "{key}: WJ Owned Custom stub must not block runtime &Value borrow"
        );
    }
}

#[test]
fn crypto_verify_password_stdlib_needs_auto_borrow() {
    let reg = SignatureRegistry::stdlib();
    let sig = reg
        .get_signature("crypto::verify_password")
        .expect("crypto::verify_password must be scanned from runtime");
    assert_eq!(
        sig.param_ownership,
        vec![OwnershipMode::Borrowed, OwnershipMode::Borrowed]
    );
    assert!(
        runtime_std_param_needs_auto_borrow_resolved(reg, "crypto::verify_password", Some(sig), 0),
        "arg0 must need auto-borrow"
    );
    assert!(
        runtime_std_param_needs_auto_borrow_resolved(reg, "crypto::verify_password", Some(sig), 1),
        "arg1 must need auto-borrow"
    );
}

#[test]
fn regex_is_match_and_mime_is_text_stdlib_need_auto_borrow() {
    let reg = SignatureRegistry::stdlib();
    for key in ["regex::is_match", "mime::is_text"] {
        let sig = reg
            .get_signature(key)
            .unwrap_or_else(|| panic!("{key} must be scanned from runtime"));
        assert!(
            runtime_std_param_needs_auto_borrow_resolved(reg, key, Some(sig), 0),
            "{key} arg0 must need auto-borrow"
        );
    }
}
