//! A program may declare a function, a module or a type that std spells the same way. What the formal of a forwarding
//! function becomes is then decided by the program's declaration, never by std's function of that spelling.
//!
//! Each test holds a pair: the program that declares the name itself, and the same program calling std. The second one
//! shows that the first is not passing because the fact is never found.

use crate::analyzer::{Analyzer, FunctionSignature, OwnershipMode, SignatureRegistry};
use crate::codegen::rust::CodeGenerator;
use crate::lexer::Lexer;
use crate::parser::{FunctionDecl, Item, Parser, Program, Type};
use crate::CompilationTarget;
use std::sync::Arc;

/// The generator as it stands after emitting `source`, and the program.
fn emitted(source: &str) -> (CodeGenerator<'static>, &'static Program<'static>) {
    let tokens = Lexer::new(source).tokenize_with_locations();
    let parser = Box::leak(Box::new(Parser::new(tokens)));
    let program: &'static Program<'static> = Box::leak(Box::new(parser.parse().expect("parse")));
    let (analyzed, registry, _) = Analyzer::new().analyze_program(program).expect("analyze");
    let mut generator = CodeGenerator::new_for_module(registry, CompilationTarget::Rust);
    generator.set_global_signature_registry(Arc::new(SignatureRegistry::stdlib().clone()));
    generator.generate_program(program, &analyzed);
    (generator, program)
}

fn function<'p>(program: &'p Program<'static>, name: &str) -> &'p FunctionDecl<'static> {
    let found = program.items.iter().find_map(|item| match item {
        Item::Function { decl, .. } if decl.name == name => Some(decl),
        _ => None,
    });
    found.unwrap_or_else(|| panic!("no function {name}"))
}

/// Every callee signature the forwarding queries see for the calls that take parameter `param` of `name`.
fn callees_of(source: &str, name: &str, param: &str) -> Vec<FunctionSignature> {
    let (generator, program) = emitted(source);
    let func = function(program, name);
    let mut seen = Vec::new();
    generator.for_each_param_call_argument_site(&func.body, param, func, &mut |sig, _| {
        seen.push(sig.clone())
    });
    seen
}

fn forwards_to_generic_std_formal(source: &str) -> bool {
    let (generator, program) = emitted(source);
    let func = function(program, "go");
    generator.param_only_forwards_to_path_asref_callees(&func.body, "path", func)
}

const GO_EXISTS: &str = "fn go(path: string) -> bool {\n    fs::exists(path)\n}\n";

#[test]
fn text_forwarded_to_a_generic_std_formal_is_recognized_by_the_rust_function() {
    assert!(
        forwards_to_generic_std_formal(&format!("use std::fs\n\n{GO_EXISTS}")),
        "`fs::exists<P: AsRef<Path>>`"
    );
    let text =
        "use std::strings\n\nfn go(path: string) -> bool {\n    strings::is_empty(path)\n}\n";
    assert!(
        !forwards_to_generic_std_formal(text),
        "`strings::is_empty<S: AsRef<str>>` borrows text as text"
    );
}

#[test]
fn a_path_formal_follows_the_signature_the_call_reads() {
    // In a library the call reads std's Windjammer declaration (`path: string`) and passes `&path` or `path.to_string()`;
    // the function then keeps its own `String`, so the call copies nothing.
    let source = format!("use std::fs\n\n{GO_EXISTS}");
    let (mut generator, program) = emitted(&source);
    let func = function(program, "go");
    let declared = FunctionSignature {
        name: "fs::exists".into(),
        param_types: vec![Type::String],
        formal_param_types: vec![Type::String],
        param_ownership: vec![OwnershipMode::Owned],
        ..Default::default()
    };
    generator.signature_registry = SignatureRegistry::empty();
    let mut global = SignatureRegistry::empty();
    global.add_function("fs::exists".into(), declared);
    generator.set_global_signature_registry(Arc::new(global));
    assert!(!generator.param_only_forwards_to_path_asref_callees(&func.body, "path", func));
}

#[test]
fn a_module_the_program_declares_is_not_the_std_module_of_that_name() {
    let own = "mod fs {\n    pub struct Path {\n        pub raw: string,\n    }\n    pub fn exists(path: Path) -> bool {\n        path.raw.len() > 0\n    }\n}\n\n";
    let go = "fn go(path: fs::Path) -> bool {\n    fs::exists(path)\n}\n";
    assert!(
        !forwards_to_generic_std_formal(&format!("{own}{go}")),
        "the program's own `fs::exists(Path)` is no `AsRef<Path>`"
    );
}

const CUTTER: &str = "struct Cutter {\n    n: int,\n}\n\nimpl Cutter {\n    fn split(self, s: string, d: string) -> int {\n        self.n + (s.len() as int) + (d.len() as int)\n    }\n}\n\n";

#[test]
fn a_binding_named_like_a_std_module_is_a_value() {
    let on_module =
        "use std::strings\n\nfn go(d: string) -> Vec<string> {\n    strings.split(\"a-b\", d)\n}\n";
    let names: Vec<String> = callees_of(on_module, "go", "d")
        .into_iter()
        .map(|s| s.name)
        .collect();
    assert_eq!(
        names,
        ["strings::split"],
        "a call through the module names its function"
    );

    // `unknown()` has no declaration, so the binding has no type; `strings.split` is still a method of that value.
    for bind in [
        "let strings = unknown()\n    strings.split(\"a-b\", d)",
        "for strings in unknown() {\n        strings.split(\"a-b\", d)\n    }",
    ] {
        let source = format!("{CUTTER}fn go(d: string) {{\n    {bind}\n}}\n");
        assert!(
            callees_of(&source, "go", "d").is_empty(),
            "no std signature for a value's method:\n{source}"
        );
    }
}

#[test]
fn a_function_value_in_a_field_is_not_a_function_of_that_name() {
    // The value's body is unknown. Another module's `helpers::store_it` is the only registered name ending in
    // `store_it`, and it says nothing about the value.
    let source = "struct Hook {\n    store_it: fn(string) -> int,\n}\n\nfn go(h: Hook, d: string) -> int {\n    (h.store_it)(d)\n}\n";
    let (mut generator, program) = emitted(source);
    let mut global = SignatureRegistry::stdlib().clone();
    let store = FunctionSignature {
        name: "helpers::store_it".into(),
        param_types: vec![Type::String],
        ..Default::default()
    };
    global.add_function("helpers::store_it".into(), store);
    generator.set_global_signature_registry(Arc::new(global));
    let func = function(program, "go");
    let mut seen = Vec::new();
    generator.for_each_param_call_argument_site(&func.body, "d", func, &mut |sig, _| {
        seen.push(sig.name.clone())
    });
    assert_eq!(seen, Vec::<String>::new());
}

#[test]
fn a_clone_given_to_a_function_value_is_not_given_to_a_function_of_that_name() {
    // `helpers::store_it` takes the list as `&mut`, as `&` or by value; each time it is not what the field holds.
    let source = "struct Hook {\n    store_it: fn(Vec<string>) -> int,\n}\n\nfn go(h: Hook, d: Vec<string>) -> int {\n    (h.store_it)(d.clone())\n}\n";
    let (mut generator, program) = emitted(source);
    let func = function(program, "go");
    let list = || Box::new(Type::Vec(Box::new(Type::String)));
    for (mode, formal) in [
        (OwnershipMode::MutBorrowed, Type::MutableReference(list())),
        (OwnershipMode::Borrowed, Type::Reference(list())),
        (OwnershipMode::Owned, *list()),
    ] {
        let mut global = SignatureRegistry::stdlib().clone();
        let store = FunctionSignature {
            name: "helpers::store_it".into(),
            param_types: vec![formal],
            param_ownership: vec![mode],
            emitted_rust_ref_params: Some(vec![mode == OwnershipMode::Borrowed]),
            ..Default::default()
        };
        global.add_function("helpers::store_it".into(), store);
        generator.set_global_signature_registry(Arc::new(global));
        let guessed = [
            generator.param_explicit_clone_targets_mut_borrow_callee(&func.body, "d", func),
            generator.param_explicit_clone_forwards_to_demoted_borrow_callee(&func.body, "d", func),
            generator
                .param_explicit_clone_forwards_to_undemoted_owned_wj_callee(&func.body, "d", func),
        ];
        assert_eq!(
            guessed, [false; 3],
            "`&mut`, borrowed, by value; helpers::store_it is {mode:?}"
        );
    }
}

/// A function that takes a list by value, in its declaration and in the Rust it is emitted as.
fn takes_list_by_value(name: &str) -> FunctionSignature {
    let formals = vec![Type::Vec(Box::new(Type::String)), Type::String];
    FunctionSignature {
        name: name.into(),
        param_types: formals.clone(),
        formal_param_types: formals,
        param_ownership: vec![OwnershipMode::Owned; 2],
        emitted_rust_ref_params: Some(vec![false, false]),
        ..Default::default()
    }
}

#[test]
fn only_a_call_of_std_reads_the_list_borrow_of_the_std_function() {
    let (mut generator, _) = emitted("use std::strings\n\nfn go() {\n}\n");
    let std = SignatureRegistry::stdlib()
        .signature_declared_at("strings::join")
        .expect("std declares `strings::join`");
    assert!(
        generator.callee_arg_is_wj_owned_rust_borrowed(std, 0),
        "`join(parts: Vec<string>, ..)` is `join(parts: &[String], ..)` in Rust"
    );

    generator.inline_module_names.insert("strings".into());
    for own in ["strings::join", "paths::join", "join"] {
        let sig = takes_list_by_value(own);
        generator
            .signature_registry
            .add_function(own.into(), sig.clone());
        assert!(
            !generator.callee_arg_is_wj_owned_rust_borrowed(&sig, 0),
            "the program's own `{own}` takes its list by value in Rust too"
        );
    }
}

#[test]
fn a_byte_list_is_a_list_of_u8() {
    let named = |name: &str| Type::Custom(name.into());
    let is_byte_list = |ty: &Type| CodeGenerator::param_type_is_byte_vec(ty);
    assert!(is_byte_list(&Type::Vec(Box::new(named("u8")))));
    assert!(is_byte_list(&Type::Parameterized(
        "Vec".into(),
        vec![named("u8")]
    )));
    // `byte` and `uint8` are no types of the language: a program that uses one declares it (`enum byte { .. }`).
    for own in ["byte", "uint8"] {
        assert!(
            !is_byte_list(&Type::Vec(Box::new(named(own)))),
            "a program's own `{own}` is not `u8`"
        );
    }
}

#[test]
fn a_program_type_named_unit_is_a_value() {
    // A Copy bag whose nested method changes it stays owned when the function returns a value.
    let facade = |ret: &str, value: &str| {
        let source = format!(
            "struct Counter {{\n    n: int,\n}}\n\nimpl Counter {{\n    fn bump(self) {{\n        self.n = self.n + 1\n    }}\n}}\n\nstruct Outer {{\n    inner: Counter,\n}}\n\nenum unit {{\n    Low,\n}}\n\nenum Level {{\n    Low,\n}}\n\nfn go(outer: Outer){ret} {{\n    outer.inner.bump()\n{value}}}\n"
        );
        let (mut generator, program) = emitted(&source);
        let func = function(program, "go");
        generator.copy_types_registry.insert("Outer".into());
        generator.current_function_params = func.parameters.clone();
        generator.param_is_owned_mut_field_method_facade(&func.body, "outer", func)
    };
    assert!(facade(" -> Level", "    Level::Low\n"), "returns a value");
    assert!(!facade("", ""), "returns nothing");
    assert!(!facade(" -> ()", ""), "returns `()`");
    assert!(
        facade(" -> unit", "    unit::Low\n"),
        "`unit` is the program's own enum, a value like any other"
    );
}

#[test]
fn a_formal_emitted_as_string_is_recorded_as_one() {
    let source = "use std::strings\n\nfn pinned(text: string) -> int {\n    strings::len(text) as int\n}\n\nfn read(text: string, n: int) -> int {\n    text.len() as int + n\n}\n\npub fn go() -> int {\n    pinned(\"a\") + read(\"b\", 1)\n}\n";
    let (generator, _) = emitted(source);
    let formals = |f: &str| {
        (
            generator.preregistered_free_function_emitted_params[f].clone(),
            generator.idiom.free_fn_string_formals[f].clone(),
        )
    };
    assert_eq!(
        formals("pinned"),
        (vec!["text: String".to_string()], vec![true])
    );
    assert_eq!(
        formals("read").1,
        [false, false],
        "`&str` and `i64`: {:?}",
        formals("read").0
    );
    assert!(generator.preregistered_free_call_arg_emits_owned_string("pinned", 0));
    assert!(!generator.preregistered_free_call_arg_emits_owned_string("read", 0));
}
