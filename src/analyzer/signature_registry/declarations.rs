use super::*;

impl SignatureRegistry {
    /// Check if a signature's ownership has changed compared to a reference registry.
    pub fn ownership_changed(old: &FunctionSignature, new: &FunctionSignature) -> bool {
        old.param_ownership != new.param_ownership
            || old.param_types != new.param_types
            || old.return_ownership != new.return_ownership
            || old.has_self_receiver != new.has_self_receiver
    }

    /// Build declaration-only signature stubs from a parsed program (no ownership inference).
    /// Used by library multipass Step 2 to seed the global registry before Step 3 convergence.
    pub fn from_program_declarations(program: &crate::parser::Program<'_>) -> Self {
        Self::from_program_declarations_in_module(program, &[])
    }

    /// Like [`from_program_declarations`] but registers impl methods under the file's module path
    /// (`quick_start::voxel_scene::VoxelScene::new`) so homonymous types do not overwrite stubs.
    pub fn from_program_declarations_in_module(
        program: &crate::parser::Program<'_>,
        module_prefix: &[String],
    ) -> Self {
        let mut registry = Self::empty();
        Self::collect_declarations_from_items(&program.items, module_prefix, &mut registry);
        registry
    }

    pub(super) fn collect_declarations_from_items(
        items: &[crate::parser::ast::core::Item<'_>],
        module_prefix: &[String],
        registry: &mut Self,
    ) {
        use crate::parser::ast::core::Item;

        for item in items {
            match item {
                Item::Function { decl, .. } => {
                    let sig = Self::signature_stub_from_decl(decl, &decl.name);
                    registry.add_function(decl.name.clone(), sig);
                }
                Item::Impl { block, .. } => {
                    let base_type_name = block
                        .type_name
                        .split('<')
                        .next()
                        .unwrap_or(&block.type_name);
                    for func in &block.functions {
                        let sig = Self::signature_stub_from_decl(func, &func.name);
                        let qualified_name = if module_prefix.is_empty() {
                            format!("{}::{}", base_type_name, func.name)
                        } else {
                            format!(
                                "{}::{}::{}",
                                module_prefix.join("::"),
                                base_type_name,
                                func.name
                            )
                        };
                        if block.trait_name.is_some() {
                            registry.record_trait_impl_method_key(
                                qualified_name.clone(),
                                block.trait_name.as_deref(),
                            );
                        } else {
                            registry
                                .inherent_method_keys
                                .insert(format!("{base_type_name}::{}", func.name));
                        }
                        registry.add_function(qualified_name, sig.clone());
                        // Never register inherent methods under the bare name — that
                        // overwrites free-function formals (`dispatch` vs `AuthApp::dispatch`
                        // MutBorrowed self → free `req: &mut ServerRequest`, P3.532).
                        // Trait impls may still seed a bare key when none exists (below).
                    }
                }
                Item::Trait { decl, .. } => {
                    for method in &decl.methods {
                        let has_self_receiver = method
                            .parameters
                            .first()
                            .is_some_and(|p| p.name == "self" || p.name == "mut self");
                        let param_types: Vec<Type> = method
                            .parameters
                            .iter()
                            .map(|p| Self::declaration_stub_param_type(p))
                            .collect();
                        let formal_param_types = param_types.clone();
                        let param_ownership: Vec<OwnershipMode> = method
                            .parameters
                            .iter()
                            .map(|p| Self::declaration_stub_param_ownership(p, false))
                            .collect();
                        let sig = FunctionSignature {
                            name: method.name.clone(),
                            param_types,
                            formal_param_types,
                            param_ownership,
                            return_type: method.return_type.clone(),
                            return_ownership: OwnershipMode::Owned,
                            has_self_receiver,
                            is_extern: false,
                            emitted_rust_ref_params: None,
                            string_ref_string_formal_params: None,
                            field_extract_params: None,
                            forwarding_borrow_params: None,
                        };
                        let key = format!("{}::{}", decl.name, method.name);
                        registry.trait_method_keys.insert(key.clone());
                        registry.add_function(key, sig);
                    }
                }
                Item::Mod { name, items, .. } => {
                    let mut nested = module_prefix.to_vec();
                    nested.push(name.clone());
                    Self::collect_declarations_from_items(items, &nested, registry);
                }
                _ => {}
            }
        }
    }

    pub(super) fn signature_stub_from_decl(
        func: &crate::parser::ast::core::FunctionDecl<'_>,
        name: &str,
    ) -> FunctionSignature {
        let has_self_receiver = func
            .parameters
            .first()
            .is_some_and(|p| p.name == "self" || p.name == "mut self");
        let param_types: Vec<Type> = func
            .parameters
            .iter()
            .map(|p| Self::declaration_stub_param_type(p))
            .collect();
        let formal_param_types = param_types.clone();
        let param_ownership: Vec<OwnershipMode> = func
            .parameters
            .iter()
            .map(|p| Self::declaration_stub_param_ownership(p, func.is_extern))
            .collect();

        FunctionSignature {
            name: name.to_string(),
            param_types,
            formal_param_types,
            param_ownership,
            return_type: func.return_type.clone(),
            return_ownership: OwnershipMode::Owned,
            has_self_receiver,
            is_extern: func.is_extern,
            emitted_rust_ref_params: None,
            string_ref_string_formal_params: None,
            field_extract_params: None,
            forwarding_borrow_params: None,
        }
    }

    /// Returns true when every ownership difference between `base` and `refined`
    /// is an Owned→Borrowed or Owned→MutBorrowed refinement on a non-text type
    /// String/`string` ↔ `&str` / `Reference(string)` is a single-function codegen
    /// text-formal refinement (discard-only `path: string` → `path: &str`), not a
    /// cross-module type collision (regression-049).
    pub(super) fn is_text_formal_type_refinement(
        a: &FunctionSignature,
        b: &FunctionSignature,
    ) -> bool {
        if a.param_types.len() != b.param_types.len() {
            return false;
        }
        let mut saw_text_refine = false;
        for (idx, (ta, tb)) in a.param_types.iter().zip(b.param_types.iter()).enumerate() {
            if a.has_self_receiver && idx == 0 {
                continue;
            }
            if ta == tb {
                continue;
            }
            let a_owned_text = Self::is_declaration_stub_text_type(ta);
            let b_owned_text = Self::is_declaration_stub_text_type(tb);
            let a_text_ref = matches!(
                ta,
                Type::Reference(inner)
                    if Self::is_declaration_stub_text_type(inner)
                        || matches!(&**inner, Type::Custom(n) if n == "str")
            );
            let b_text_ref = matches!(
                tb,
                Type::Reference(inner)
                    if Self::is_declaration_stub_text_type(inner)
                        || matches!(&**inner, Type::Custom(n) if n == "str")
            );
            if (a_owned_text && b_text_ref) || (b_owned_text && a_text_ref) {
                saw_text_refine = true;
                continue;
            }
            return false;
        }
        saw_text_refine
    }

    /// (i.e. body analysis narrowed the ownership from the initial stub).
    ///
    /// For text types (String/string), Owned→Borrowed changes the Rust type
    /// (String → &str), so it IS a genuine collision. For non-text types like
    /// Vec<T>, Owned→Borrowed only adds `&` which auto-borrow handles.
    pub(super) fn is_ownership_refinement(
        base: &FunctionSignature,
        refined: &FunctionSignature,
    ) -> bool {
        if base.param_ownership.len() != refined.param_ownership.len() {
            return false;
        }
        if base.param_types.len() != base.param_ownership.len() {
            return false;
        }
        base.param_ownership
            .iter()
            .zip(refined.param_ownership.iter())
            .zip(base.param_types.iter())
            .enumerate()
            .all(|(idx, ((b, r), ty))| {
                b == r
                    || (matches!(b, OwnershipMode::Owned)
                        && matches!(r, OwnershipMode::Borrowed | OwnershipMode::MutBorrowed)
                        && !Self::is_declaration_stub_text_type(ty)
                        && !(base.has_self_receiver && idx == 0))
            })
    }

    /// A signature with all params Owned and at least one non-text, non-Copy
    /// param type is almost certainly a declaration stub (pre-body-analysis),
    /// not a genuinely different function that happens to consume its arguments.
    pub(super) fn is_likely_declaration_stub_with_nontrivial_params(
        sig: &FunctionSignature,
    ) -> bool {
        if sig.param_ownership.is_empty() {
            return false;
        }
        let all_owned = sig
            .param_ownership
            .iter()
            .all(|o| matches!(o, OwnershipMode::Owned));
        if !all_owned {
            return false;
        }
        sig.param_types.iter().enumerate().any(|(idx, ty)| {
            if sig.has_self_receiver && idx == 0 {
                return false;
            }
            !Self::is_declaration_stub_text_type(ty)
                && !matches!(ty, Type::Reference(_) | Type::MutableReference(_))
                && !crate::codegen::rust::method_call_analyzer::MethodCallAnalyzer::is_copy_type_annotation_pub(ty)
        })
    }

    pub(super) fn is_declaration_stub_text_type(ty: &Type) -> bool {
        matches!(ty, Type::String)
            || matches!(ty, Type::Custom(name) if name == "string" || name == "String")
    }

    pub(super) fn declaration_stub_param_type(param: &crate::parser::Parameter<'_>) -> Type {
        // Plain `string` in an item signature is owned `String` (E0053) — do not stub as &str.
        param.type_.clone()
    }

    pub(super) fn declaration_stub_param_ownership(
        param: &crate::parser::Parameter<'_>,
        is_extern: bool,
    ) -> OwnershipMode {
        match param.name.as_str() {
            "mut self" => OwnershipMode::MutBorrowed,
            "self" => OwnershipMode::Borrowed,
            _ if is_extern && Self::is_declaration_stub_text_type(&param.type_) => {
                OwnershipMode::Borrowed
            }
            _ if Self::is_declaration_stub_text_type(&param.type_) => OwnershipMode::Owned,
            _ => OwnershipMode::Owned,
        }
    }
}
