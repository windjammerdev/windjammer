//! The std function a call names, decided by declaration (C3), and the signatures std publishes for it.
//!
//! A std function's Windjammer declaration takes an owned `delimiter: string` where the Rust function behind it takes
//! `delimiter: &str`. A call site needs that borrow, and only for a call that really names std: a program's own module
//! `strings`, its own `struct Connection` or its own `join` is another function with the same spelling, and std's
//! contract says nothing about it.

use super::CodeGenerator;
use crate::analyzer::{FunctionSignature, SignatureRegistry};

/// What std publishes for one function; empty when the call names a function of the program.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct StdCallee {
    /// The signature callers see: std's own, with the borrows of the runtime boundary applied to it.
    pub(crate) declared: Option<&'static FunctionSignature>,
    /// The Rust function of the runtime crate, as scanned from its source.
    pub(crate) runtime: Option<&'static FunctionSignature>,
}

impl StdCallee {
    /// The signatures std publishes under `path` (`strings::join`, `Connection::query`). The caller has already
    /// decided that the path names std.
    pub(crate) fn at(path: &str) -> Self {
        Self {
            declared: SignatureRegistry::stdlib().signature_declared_at(path),
            runtime: SignatureRegistry::runtime_declaration(path),
        }
    }
}

impl<'ast> CodeGenerator<'ast> {
    /// The std function `callee_name` names in this file, empty when it names one of the program's or a package's.
    pub(in crate::codegen::rust) fn std_callee(&self, callee_name: &str) -> StdCallee {
        // A path written from `std::` names std's function, also beside a program's own `strings`: a renamed std import
        // keeps the full path there (`resolve::std_renames`).
        if let Some(path) = callee_name
            .strip_prefix("std::")
            .filter(|p| p.contains("::"))
        {
            return StdCallee::at(path);
        }
        if self.path_names_program_item(callee_name) {
            return StdCallee::default();
        }
        // The file's imports: `use std::strings::join` then `join(..)`, `use std::log` then `error(..)`.
        let path = self.signature_lookup_callee_name(callee_name);
        let path = path.strip_prefix("std::").unwrap_or(&path);
        // Without an import that brings it in, a bare name is never std's.
        if !path.contains("::") || self.path_names_program_item(path) {
            return StdCallee::default();
        }
        StdCallee::at(path)
    }

    /// True when the owner of a path call (`strings` in `strings::join`, `Connection` in `Connection::query`) is
    /// declared by the program or by a package it depends on, in the scope of this file.
    fn path_names_program_item(&self, path: &str) -> bool {
        let Some((owner, _)) = path.rsplit_once("::") else {
            return false;
        };
        let head = path.split("::").next().unwrap_or(path);
        if self.same_crate_callee_key(path).is_some()
            || self.path_call_through_same_crate_use(path)
            || self.inline_module_names.contains(head)
            || self.idiom.dependency_crates.contains(head)
            || self.is_unit_declared_type(owner)
            || self.idiom.dependency_imported_types.contains(owner)
        {
            return true;
        }
        // A value of a type another module declares, used here without importing the type. A file that uses the std
        // module exporting that name means std's type.
        let std_module = SignatureRegistry::stdlib().runtime_module_for_type(owner);
        self.type_defining_modules.contains_key(owner)
            && !std_module.is_some_and(|m| self.is_imported_runtime_std_module(m))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analyzer::OwnershipMode;
    use crate::ir::emission_contract::callee_emits_shared_rust_ref_param;
    use crate::parser::Type;
    use crate::CompilationTarget;

    fn generator() -> CodeGenerator<'static> {
        CodeGenerator::new(SignatureRegistry::new(), CompilationTarget::Rust)
    }

    fn names_std(g: &CodeGenerator<'_>, callee: &str) -> bool {
        g.std_callee(callee).runtime.is_some()
    }

    #[test]
    fn a_path_names_std_unless_the_program_declares_its_owner() {
        let g = generator();
        for std in [
            "strings::join",
            "std::strings::join",
            "Connection::query",
            "fs::write",
        ] {
            assert!(names_std(&g, std), "{std}");
        }
        assert!(
            !names_std(&g, "join"),
            "no import brings a bare `join` into scope"
        );
        assert!(
            !names_std(&g, "crate::strings::join"),
            "a path from the crate root is the program's"
        );

        let mut own = generator();
        own.inline_module_names.insert("strings".into());
        own.idiom
            .same_crate_use_paths
            .insert("fs".into(), "crate::fs".into());
        own.user_declared_struct_names.insert("Connection".into());
        own.idiom.dependency_crates.insert("json".into());
        for program in [
            "strings::join",
            "fs::write",
            "Connection::query",
            "json::get",
        ] {
            assert!(!names_std(&own, program), "{program}");
        }
        assert!(
            names_std(&own, "csv::parse"),
            "a std module whose name the program does not use"
        );
    }

    #[test]
    fn a_type_declared_in_another_module_is_std_only_where_std_is_imported() {
        let mut g = generator();
        g.type_defining_modules
            .insert("Connection".into(), vec![vec!["store".into()]]);
        assert!(
            !names_std(&g, "Connection::query"),
            "a value of the crate's own `Connection`, used without its import"
        );
        g.runtime_std_module_imports.insert("db".into());
        assert!(
            names_std(&g, "Connection::query"),
            "this file uses `std::db`"
        );
    }

    #[test]
    fn a_type_of_a_std_file_built_with_a_library_is_std() {
        // A library build holds the declarations of the std files it uses among its own; no module of it is theirs.
        let mut g = generator();
        g.idiom.crate_user_type_names.insert("HashMap".into());
        assert!(g.std_callee("HashMap::get").declared.is_some());
    }

    #[test]
    fn an_import_brings_a_bare_name_into_scope() {
        let mut g = generator();
        g.import_fn_alias_map
            .insert("glue".into(), "strings::join".into());
        assert!(names_std(&g, "glue"), "`use std::strings::join as glue`");
    }

    /// `Connection::query(self, sql: string, args: Vec<string>)` with owned formals, as a program declares and emits
    /// it. Std's own declaration has the same shape.
    fn own_query() -> FunctionSignature {
        let formals = vec![
            Type::Custom("Self".into()),
            Type::String,
            Type::Vec(Box::new(Type::String)),
        ];
        FunctionSignature {
            name: "Connection::query".into(),
            param_types: formals.clone(),
            formal_param_types: formals,
            param_ownership: vec![
                OwnershipMode::Borrowed,
                OwnershipMode::Owned,
                OwnershipMode::Owned,
            ],
            has_self_receiver: true,
            emitted_rust_ref_params: Some(vec![true, false, false]),
            ..Default::default()
        }
    }

    #[test]
    fn a_program_module_never_takes_the_borrow_of_the_std_function_it_is_spelled_like() {
        // `strings::split(text: string, delimiter: string)`, owned in the program's own module `strings`.
        let own = FunctionSignature {
            name: "strings::split".into(),
            param_types: vec![Type::String; 2],
            formal_param_types: vec![Type::String; 2],
            param_ownership: vec![OwnershipMode::Owned; 2],
            emitted_rust_ref_params: Some(vec![false; 2]),
            ..Default::default()
        };
        let refreshed = |declared: bool| {
            let mut g = generator();
            g.signature_registry
                .add_function("strings::split".into(), own.clone());
            if declared {
                g.inline_module_names.insert("strings".into());
            }
            g.refresh_call_site_signature_for_arg(Some(own.clone()), "strings::split", 1)
                .expect("a signature")
        };
        assert!(
            !callee_emits_shared_rust_ref_param(&refreshed(true), 1),
            "the program's `delimiter: string` is owned"
        );
        assert!(
            callee_emits_shared_rust_ref_param(&refreshed(false), 1),
            "std's `delimiter: &str` is borrowed"
        );
    }

    #[test]
    fn a_program_method_never_takes_the_borrow_of_the_std_method_it_is_spelled_like() {
        let refreshed = |declared: bool| {
            let mut g = generator();
            g.signature_registry
                .add_function("Connection::query".into(), own_query());
            if declared {
                g.user_declared_struct_names.insert("Connection".into());
            }
            g.refresh_call_site_signature_for_arg(Some(own_query()), "Connection::query", 0)
                .expect("a signature")
        };
        assert!(
            !callee_emits_shared_rust_ref_param(&refreshed(true), 1),
            "the program's `sql: string` is owned"
        );
        assert!(
            callee_emits_shared_rust_ref_param(&refreshed(false), 1),
            "std's `sql: impl AsRef<str>` is borrowed"
        );
    }
}
