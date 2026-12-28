#![cfg(not(any(
    feature = "parser_tests",
    feature = "analyzer_tests",
    feature = "codegen_tests",
    feature = "interpreter_tests",
    feature = "conformance_tests",
    feature = "integration_tests",
)))]

//! A text literal passed to an `extern fn` keeps its `string_to_ffi(..)` conversion: the generated declaration takes an
//! `FfiString`, so the literal is not peeled to a bare `&str` the way it is for an ordinary callee.

#[path = "common/test_utils.rs"]
mod test_utils;

use windjammer::analyzer::{FunctionSignature, OwnershipMode, SignatureRegistry};
use windjammer::parser::ast::Type;

#[test]
fn extern_fn_text_literals_keep_the_ffi_conversion() {
    let source = r#"
extern fn draw_label(text: string, id: i32) -> i32
extern fn tag_pair(a: string, b: string) -> i32

pub fn show() -> i32 {
    draw_label("hello", 1) + tag_pair("left", "right")
}
"#;
    let generated = test_utils::compile_single(source);
    for lit in ["hello", "left", "right"] {
        assert!(
            generated.contains(&format!("string_to_ffi(\"{lit}\".to_string())")),
            "extern text literal `{lit}` must keep string_to_ffi. Got:\n{generated}"
        );
    }
}

/// `fn <name>(text: string) -> i32` as another module's or a dependency's metadata registers it: the text formal is a
/// borrowed `&str`, and `emitted` says whether codegen recorded that formal as a shared Rust reference.
fn text_fn_sig(name: &str, is_extern: bool, emitted: Option<Vec<bool>>) -> FunctionSignature {
    FunctionSignature {
        name: name.to_string(),
        param_types: vec![Type::Reference(Box::new(Type::Custom("str".into())))],
        formal_param_types: vec![Type::String],
        param_ownership: vec![OwnershipMode::Borrowed],
        return_type: Some(Type::Int32),
        return_ownership: OwnershipMode::Owned,
        has_self_receiver: false,
        is_extern,
        emitted_rust_ref_params: emitted,
        string_ref_string_formal_params: None,
        field_extract_params: None,
        forwarding_borrow_params: None,
    }
}

fn compile_with(source: &str, entries: &[(&str, FunctionSignature)]) -> String {
    let mut sigs = SignatureRegistry::new();
    for (key, sig) in entries {
        sigs.add_function(key.to_string(), sig.clone());
    }
    test_utils::compile_with_external_sigs(source, &sigs)
}

fn assert_keeps_ffi_conversion(generated: &str, lit: &str) {
    assert!(
        generated.contains(&format!("string_to_ffi(\"{lit}\".to_string())")),
        "extern text literal `{lit}` must keep string_to_ffi. Got:\n{generated}"
    );
}

/// A module-qualified extern (`ffi::draw_label`, declared in a sibling `ffi` module of the library) is decided by its
/// declaration like a bare one: the path-qualified dependency lookup must not peel its literal to a bare `&str`.
#[test]
fn a_module_qualified_extern_text_literal_keeps_the_ffi_conversion() {
    let source = r#"
pub fn show() -> i32 {
    ffi::draw_label("hello")
}
"#;
    let generated = compile_with(
        source,
        &[("ffi::draw_label", text_fn_sig("draw_label", true, None))],
    );
    assert_keeps_ffi_conversion(&generated, "hello");
}

/// An extern a dependency publishes, called through the dependency's path.
#[test]
fn a_dependency_extern_text_literal_keeps_the_ffi_conversion() {
    let source = r#"
pub fn show() -> i32 {
    uikit::ffi::draw_label("hello")
}
"#;
    let generated = compile_with(
        source,
        &[(
            "uikit::ffi::draw_label",
            text_fn_sig("draw_label", true, None),
        )],
    );
    assert_keeps_ffi_conversion(&generated, "hello");
}

/// The callee this file declares is an extern; a same-named non-extern function of another module, with a `&str`
/// formal, is not this declaration and must not vote the literal a peeled `&str`.
#[test]
fn an_extern_callee_ignores_a_non_extern_homonyms_str_formal() {
    let source = r#"
extern fn draw_label(text: string) -> i32

pub fn show() -> i32 {
    draw_label("hello")
}
"#;
    let generated = compile_with(
        source,
        &[(
            "draw_label",
            text_fn_sig("draw_label", false, Some(vec![true])),
        )],
    );
    assert_keeps_ffi_conversion(&generated, "hello");
}

/// The other direction: the callee this file declares is an ordinary function, and an extern of the same name
/// elsewhere does not stop the literal from matching its emitted formal (a bare literal for `&str`, owned for
/// `String`), so there is no E0308.
#[test]
fn a_non_extern_callee_keeps_its_literal_peel_beside_an_extern_homonym() {
    let source = r#"
fn label_len(text: string) -> i32 {
    text.len() as i32
}

pub fn show() -> i32 {
    label_len("hello")
}
"#;
    let generated = compile_with(
        source,
        &[(
            "label_len",
            text_fn_sig("label_len", true, Some(vec![true])),
        )],
    );
    assert!(
        !generated.contains("string_to_ffi"),
        "an ordinary callee gets no FFI conversion. Got:\n{generated}"
    );
    if generated.contains("fn label_len(text: &str)") {
        assert!(
            generated.contains("label_len(\"hello\")"),
            "a `&str` formal takes the bare literal. Got:\n{generated}"
        );
    } else {
        assert!(
            generated.contains("fn label_len(text: String)")
                && generated.contains("label_len(\"hello\".to_string())"),
            "a `String` formal takes the owned literal. Got:\n{generated}"
        );
    }
}

/// A module-qualified call resolved to a non-extern declaration is decided by that declaration: an extern of the same
/// simple name in another module (`ffi::draw_label`) does not make `render::draw_label` an extern call.
#[test]
fn a_qualified_non_extern_callee_ignores_an_extern_homonym_in_another_module() {
    let source = r#"
pub fn show() -> i32 {
    render::draw_label("hello")
}
"#;
    let generated = compile_with(
        source,
        &[
            ("render::draw_label", text_fn_sig("draw_label", false, None)),
            ("ffi::draw_label", text_fn_sig("draw_label", true, None)),
        ],
    );
    assert!(
        !generated.contains("string_to_ffi"),
        "render::draw_label is not extern; the ffi homonym must not vote. Got:\n{generated}"
    );
}

/// A lowercase module-qualified call whose signature is found only under another module's key (`render::draw_label`
/// registered for the call `ffi::draw_label`) is decided by that signature's declared `is_extern`: an extern
/// declaration makes it an `unsafe` call.
#[test]
fn a_qualified_call_matched_under_another_modules_key_follows_the_declared_extern() {
    let source = r#"
pub fn show() -> i32 {
    ffi::draw_label("hello")
}
"#;
    let generated = compile_with(
        source,
        &[("render::draw_label", text_fn_sig("draw_label", true, None))],
    );
    assert!(
        generated.contains("(unsafe { ffi::draw_label("),
        "an extern declaration makes the call unsafe. Got:\n{generated}"
    );
}

/// The same shape with a non-extern declaration is a plain call: no `unsafe`, no FFI conversion.
#[test]
fn a_qualified_call_matched_under_another_modules_key_follows_a_non_extern_declaration() {
    let source = r#"
pub fn show() -> i32 {
    ffi::draw_label("hello")
}
"#;
    let generated = compile_with(
        source,
        &[("render::draw_label", text_fn_sig("draw_label", false, None))],
    );
    assert!(
        !generated.contains("unsafe") && !generated.contains("string_to_ffi"),
        "a non-extern declaration makes a plain call. Got:\n{generated}"
    );
}
