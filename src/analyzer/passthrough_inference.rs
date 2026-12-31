//! Passthrough ownership inference for the analyzer.
//! Multi-pass inference that matches parameter ownership to callee signatures
//! when a parameter is simply passed through to another function.

use crate::parser::*;

use super::callee_links::CalleeForm;
use super::stdlib_method_traits;
use super::{Analyzer, OwnershipMode, SignatureRegistry};
use crate::ir::local_scope::LocalCallees;

mod field_move_queries;
mod field_only_param_use;
mod field_projection_formal_modes;
mod hashmap_key_uses;
mod method_call_collection;
mod passthrough_call_collection;
mod type_base_resolution;

impl<'ast> Analyzer<'ast> {
    pub(crate) fn is_windjammer_text_param_type(t: &Type) -> bool {
        matches!(t, Type::String)
            || matches!(
                t,
                Type::Custom(name) if matches!(name.as_str(), "string" | "String" | "str")
            )
            || matches!(
                t,
                Type::Reference(inner) if matches!(&**inner, Type::Custom(s) if s == "str")
            )
    }

    /// Resolve the static type backing a method-call receiver (`self`, param, `self.field`, …).
    pub(crate) fn infer_receiver_type_base(
        &self,
        object: &Expression,
        func: &FunctionDecl<'ast>,
    ) -> Option<String> {
        if let Some(declared) = self.named_receiver_type(object) {
            return Some(declared);
        }
        match object {
            Expression::Identifier { name, .. } if name == "self" => func
                .parent_type
                .as_ref()
                .map(|p| Self::strip_type_generics(p)),
            Expression::Identifier { name, .. } => func
                .parameters
                .iter()
                .find(|p| &p.name == name)
                .and_then(|p| Self::type_to_struct_base(&p.type_)),
            Expression::FieldAccess {
                object: inner,
                field,
                ..
            } => {
                let inner_base = self.infer_receiver_type_base(inner, func)?;
                self.lookup_struct_fields_for_type(&inner_base)
                    .and_then(|m| m.get(field.as_str()))
                    .and_then(Self::type_to_struct_base)
            }
            Expression::MethodCall {
                object: inner,
                method,
                ..
            } => {
                // Type-preserving methods (registry return `Self`) keep the receiver type.
                let recv = self.infer_receiver_type_base(inner, func);
                let registry = SignatureRegistry::stdlib();
                if super::stdlib_method_traits::method_is_type_preserving_qualified(
                    method,
                    recv.as_deref(),
                    registry,
                ) {
                    return recv.or_else(|| self.infer_receiver_type_base(inner, func));
                }
                None
            }
            Expression::Index { object: inner, .. } => {
                let collection_type = self.infer_receiver_type_base(inner, func)?;
                self.lookup_struct_fields_for_type(&collection_type)
                    .and(None)
                    .or_else(|| {
                        // Vec<T>, array, etc.: strip Vec wrapper to get element type.
                        // Look up the collection type as a generic (e.g. Vec<DialogueConsequence>).
                        // For now, check the struct fields registry for the inner type's
                        // generic parameter.
                        let inner_base = self.infer_receiver_type_base(inner, func)?;
                        // Try resolving through field types: if inner is self.field,
                        // look up the field type and extract the generic parameter.
                        self.resolve_index_element_type(&inner_base, inner, func)
                    })
            }
            Expression::Unary {
                op: UnaryOp::Ref | UnaryOp::MutRef,
                operand,
                ..
            } => self.infer_receiver_type_base(operand, func),
            _ => None,
        }
    }

    /// Static type for `self...` receivers inside an `impl`, for `Type::method` registry keys.
    pub(crate) fn static_value_type_of_self_rooted_expr(
        &self,
        _program: &Program<'ast>,
        impl_type_base: &str,
        expr: &Expression<'ast>,
    ) -> Option<Type> {
        match expr {
            Expression::Identifier { name, .. } if name == "self" => {
                Some(Type::Custom(impl_type_base.to_string()))
            }
            Expression::FieldAccess { object, field, .. } => {
                let inner_ty =
                    self.static_value_type_of_self_rooted_expr(_program, impl_type_base, object)?;
                let inner_base = Self::type_to_struct_base(&inner_ty)?;
                self.lookup_struct_fields_for_type(&inner_base)
                    .and_then(|m| m.get(field.as_str()))
                    .cloned()
            }
            Expression::Unary {
                op: UnaryOp::Ref | UnaryOp::MutRef,
                operand,
                ..
            } => self.static_value_type_of_self_rooted_expr(_program, impl_type_base, operand),
            Expression::Index { object, .. } => {
                let base =
                    self.static_value_type_of_self_rooted_expr(_program, impl_type_base, object)?;
                match &base {
                    Type::Vec(inner) | Type::Array(inner, _) => Some((**inner).clone()),
                    Type::Parameterized(name, params) if name == "Vec" && !params.is_empty() => {
                        Some(params[0].clone())
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// MULTI-PASS: Infer ownership from pass-through calls using signature registry
    /// If param is ONLY passed to functions whose signatures are known, match their ownership
    pub(super) fn infer_passthrough_ownership(
        &self,
        param_name: &str,
        param_type: &Type,
        body: &[&'ast Statement<'ast>],
        registry: &SignatureRegistry,
        current_func_name: &str,
        func: &FunctionDecl<'ast>,
    ) -> Option<OwnershipMode> {
        // TDD: Check for METHOD CALLS ON the parameter first (e.g., grid.set(42))
        // This determines if parameter needs &mut based on method's self type
        //
        // THE WINDJAMMER WAY: Multi-pass compilation makes this work
        // - Pass 1: Grid::set isn't registered yet, fallback to other inference
        // - Pass 2: Grid::set is registered, we look it up and see it needs &mut self
        // - Result: fill_grid(grid: &mut Grid) correctly inferred!
        if let Some(method_self_mode) =
            self.infer_from_method_calls_on_param(param_name, body, registry, Some(param_type))
        {
            return Some(method_self_mode);
        }

        // Then check for pass-through calls (parameter passed AS argument)
        // (func_name, arg_position, is_self_field_call, form)
        let mut passthrough_calls: Vec<(String, usize, bool, CalleeForm)> = Vec::new();
        self.collect_passthrough_calls(param_name, body, func, &mut passthrough_calls);

        if crate::debug_env::enabled("WJ_DEBUG_PASSTHROUGH") {
            crate::neprintln!(
                "[PASSTHROUGH] fn={} param={} calls={:?}",
                current_func_name,
                param_name,
                passthrough_calls
            );
        }

        // Skip recursive calls to the current function to break circular ownership inference.
        // Without this, recursive functions like `traverse(bvh, ray)` calling `traverse(bvh, ray)`
        // would see their own Owned signature and keep inferring Owned, preventing convergence.
        // BUT: self.field.method() calls are on a DIFFERENT type even if the method name matches,
        // so don't filter those (e.g., Merchant::add_item calling self.inventory.add_item).
        passthrough_calls
            .retain(|(func_name, _, is_field, _)| *is_field || func_name != current_func_name);

        if passthrough_calls.is_empty() {
            return None;
        }

        let mut inferred_mode: Option<OwnershipMode> = None;
        let std_collection_param = matches!(
            Self::param_receiver_type_name(param_type)
                .map(crate::type_classification::std_type_name),
            Some("Vec" | "HashMap" | "HashSet" | "BTreeMap" | "BTreeSet" | "VecDeque")
        );
        for (func_name, arg_position, _is_field, form) in &passthrough_calls {
            let is_bare_fn_call = &(*form == CalleeForm::Bare);
            // Iterator adapters called on a std collection borrow it (codegen inserts `.iter()`); the
            // by-value `self` of `Iterator::sum` says nothing about the collection itself.
            if std_collection_param
                && !is_bare_fn_call
                && super::stdlib_method_traits::ITERATOR_ONLY_ADAPTERS
                    .contains(&func_name.rsplit("::").next().unwrap_or(func_name.as_str()))
            {
                continue;
            }
            // Method names (`get`, `clear`, …) collide across thousands of engine metadata
            // entries — require type-qualified keys (`HashMap::get`) for method passthrough.
            // But bare function calls like `set_if(grid)` use unqualified names that are
            // unique in the registry, so allow them through.
            // For unqualified method calls, the only method of that name is unambiguous and safe to use.
            let unqualified_method = !func_name.contains("::") && !is_bare_fn_call;
            if unqualified_method && registry.only_method_named(func_name).is_none() {
                continue;
            }
            // Look up the callee signature (a bare call to an imported name: that free function), then:
            // 1. Exact name (e.g., "place_marker" or "StationBuilder::place_marker")
            // 2. Suffix match (e.g., find "Type::method" from "method")
            // 3. Simple name from qualified (e.g., "place_marker" from "station_builder::place_marker")
            //    This handles cross-crate calls where metadata stores the simple name
            //    but the call site uses the module-qualified name.
            let sig = match is_bare_fn_call
                .then(|| self.imported_free_function(registry, func_name))
                .flatten()
                .or_else(|| {
                    if unqualified_method {
                        registry.only_method_named(func_name)
                    } else {
                        registry.lookup_method(func_name)
                    }
                }) {
                Some(s) => s,
                None => {
                    if let Some(s) = registry.get_signature(func_name) {
                        s
                    } else if let Some(simple) = func_name.rsplit("::").next() {
                        // a method its type does not register yet is unknown, never the free function of its name
                        if simple != func_name && *form != CalleeForm::Method {
                            match registry.get_signature(simple) {
                                Some(s) => s,
                                None => {
                                    continue;
                                }
                            }
                        } else {
                            continue;
                        }
                    } else {
                        continue;
                    }
                }
            };
            if crate::debug_env::enabled("WJ_DEBUG_PASSTHROUGH") {
                crate::neprintln!(
                    "[PASSTHROUGH] fn={} callee={} found sig ownership={:?} has_self={}",
                    current_func_name,
                    func_name,
                    sig.param_ownership,
                    sig.has_self_receiver
                );
            }
            if *is_bare_fn_call && sig.has_self_receiver {
                continue;
            } // a bare call names a free fn, not a method homonym
            let adjusted_position = if sig.has_self_receiver {
                *arg_position + 1
            } else {
                *arg_position
            };
            if adjusted_position >= sig.param_ownership.len()
                && !(sig.is_extern && Self::is_windjammer_text_param_type(param_type))
            {
                continue;
            }
            if let Some(expected_ty) = sig.param_types.get(adjusted_position) {
                if !self.passthrough_types_compatible(expected_ty, param_type) {
                    continue;
                }
            }
            // Extern FFI callees take owned `String`, but Windjammer wrappers with `string`
            // formals keep Borrowed — codegen converts at the FFI boundary (string_to_ffi).
            let ownership = if sig.is_extern && Self::is_windjammer_text_param_type(param_type) {
                OwnershipMode::Borrowed
            } else if let Some(&own) = sig.param_ownership.get(adjusted_position) {
                // WJ `std/*.wj` stubs declare `string` Owned while runtime Rust is AsRef/&str.
                // Merge can leave registry Owned; call sites already pass `&arg`. Do not
                // inherit Owned into the caller (wipes Phase-2 `&str` demotion — demoted_str).
                if matches!(own, OwnershipMode::Owned)
                    && Self::is_windjammer_text_param_type(param_type)
                    && crate::codegen::rust::stdlib_method_traits::callee_path_is_runtime_std(
                        func_name,
                    )
                    && sig.param_types.get(adjusted_position).is_some_and(|ty| {
                        Self::is_windjammer_text_param_type(ty)
                            || matches!(
                                ty,
                                Type::Reference(inner)
                                    if Self::is_windjammer_text_param_type(inner)
                            )
                    })
                {
                    OwnershipMode::Borrowed
                } else {
                    own
                }
            } else {
                continue;
            };
            // TDD FIX: Use the STRONGEST ownership mode, not Owned on conflict.
            // In Rust, &mut T can always be reborrowed as &T, so:
            //   MutBorrowed + Borrowed → MutBorrowed (caller provides &mut, callees reborrow as needed)
            //   MutBorrowed + Owned → Owned (one callee consumes it)
            //   Borrowed + Owned → Owned (one callee consumes it)
            // The old code returned Owned whenever any two modes disagreed, which broke
            // the common pattern of passing a &mut parameter to both mutating and read-only functions.
            inferred_mode = Some(match (inferred_mode, ownership) {
                (None, mode) => mode,
                (Some(OwnershipMode::Owned), _) | (_, OwnershipMode::Owned) => OwnershipMode::Owned,
                (Some(OwnershipMode::MutBorrowed), _) | (_, OwnershipMode::MutBorrowed) => {
                    OwnershipMode::MutBorrowed
                }
                _ => OwnershipMode::Borrowed,
            });
        }

        inferred_mode
    }

    /// TDD: Infer ownership from method calls made ON the parameter
    /// E.g., `grid.set(42)` where `set(&mut self, ...)` → grid needs `&mut Grid`
    /// E.g., `grid.get(0)` where `get(&self, ...)` → grid needs `&Grid`
    pub(crate) fn infer_from_method_calls_on_param(
        &self,
        param_name: &str,
        body: &[&'ast Statement<'ast>],
        registry: &SignatureRegistry,
        param_type: Option<&Type>,
    ) -> Option<OwnershipMode> {
        let mut method_calls = Vec::new();
        self.collect_method_calls_on_param(param_name, body, &mut method_calls);

        if method_calls.is_empty() {
            return None;
        }

        let type_base = param_type.and_then(Self::type_to_struct_base);
        let mut max_mode: Option<OwnershipMode> = None;

        for method_name in &method_calls {
            // Iterator adapters on a std collection borrow it (see `ITERATOR_ONLY_ADAPTERS`).
            if matches!(
                type_base
                    .as_deref()
                    .map(crate::type_classification::std_type_name),
                Some("Vec" | "HashMap" | "HashSet" | "BTreeMap" | "BTreeSet" | "VecDeque")
            ) && super::stdlib_method_traits::ITERATOR_ONLY_ADAPTERS
                .contains(&method_name.as_str())
            {
                continue;
            }
            // PRIORITY: Type-qualified lookup (e.g. MannequinCache::clear)
            // prevents collision with Vec::clear, HashMap::clear, etc.
            // A bound-typed parameter's method is the trait's, never a same-named method of another trait.
            let declared =
                param_type.and_then(|ty| self.bound_method_signature(ty, method_name, registry));
            let sig = declared.or_else(|| {
                super::stdlib_method_traits::lookup_callable_signature(
                    method_name,
                    type_base.as_deref(),
                    registry,
                )
            });
            if let Some(sig) = sig {
                if let Some(&self_ownership) = sig.param_ownership.first() {
                    max_mode = Some(match max_mode {
                        None => self_ownership,
                        Some(current) => match (current, self_ownership) {
                            (OwnershipMode::Owned, _) | (_, OwnershipMode::Owned) => {
                                OwnershipMode::Owned
                            }
                            (OwnershipMode::MutBorrowed, _) | (_, OwnershipMode::MutBorrowed) => {
                                OwnershipMode::MutBorrowed
                            }
                            _ => OwnershipMode::Borrowed,
                        },
                    });
                }
            }
        }

        max_mode
    }

    pub(crate) fn collect_passthrough_from_expr(
        &self,
        param_name: &str,
        expr: &Expression,
        func: &FunctionDecl<'ast>,
        locals: &LocalCallees,
        results: &mut Vec<(String, usize, bool, CalleeForm)>,
    ) {
        match expr {
            Expression::Call {
                function,
                arguments,
                ..
            } => {
                let form = if matches!(&**function, Expression::Identifier { .. }) {
                    CalleeForm::Bare
                } else {
                    CalleeForm::Path
                };
                let is_bare = form == CalleeForm::Bare;
                // A plain call of a local binding (a closure, a parameter) calls that binding, never the registered
                // function of the same name: the shared local-scope rule (`LocalCallees`), as the IR resolves it.
                let calls_local = is_bare && locals.calls_local(expr);
                for (i, (_name, arg)) in arguments.iter().enumerate() {
                    if !calls_local && self.expr_is_identifier(arg, param_name) {
                        if let Some(func_name) = self.extract_function_name(function) {
                            results.push((func_name, i, false, form));
                        }
                    }
                }
                self.collect_passthrough_from_expr(param_name, function, func, locals, results);
                for (_name, arg) in arguments {
                    self.collect_passthrough_from_expr(param_name, arg, func, locals, results);
                }
            }
            Expression::MethodCall {
                object,
                method,
                arguments,
                ..
            } => {
                let is_self_field_call = matches!(&**object, Expression::FieldAccess { object: inner, .. }
                    if matches!(&**inner, Expression::Identifier { name, .. } if name == "self"));
                for (i, (_, arg)) in arguments.iter().enumerate() {
                    if self.expr_is_identifier(arg, param_name) {
                        // `strings.len(x)` / `std::strings.trim(x)` parse as MethodCall on a
                        // module path, not a typed receiver. Key as `strings::len` (not bare
                        // `len`) so AsRef runtime formals resolve — bare `len` collided with
                        // Owned homonyms and forced Owned (demoted_str / parse_body).
                        let method_key =
                            self.module_or_type_qualified_callee_key(object, method, func);
                        let is_method = !method_key.contains("::")
                            || self.infer_receiver_type_base(object, func).is_some();
                        let form = if is_method {
                            CalleeForm::Method
                        } else {
                            CalleeForm::Path
                        };
                        results.push((method_key, i, is_self_field_call, form));
                    }
                }
                self.collect_passthrough_from_expr(param_name, object, func, locals, results);
                for (_, arg) in arguments {
                    self.collect_passthrough_from_expr(param_name, arg, func, locals, results);
                }
            }
            Expression::TryOp { expr, .. } => {
                self.collect_passthrough_from_expr(param_name, expr, func, locals, results);
            }
            Expression::Block { statements, .. } => {
                for stmt in statements {
                    self.collect_passthrough_from_stmt(param_name, stmt, func, locals, results);
                }
            }
            Expression::Unary { operand, .. } => {
                self.collect_passthrough_from_expr(param_name, operand, func, locals, results);
            }
            Expression::Cast { expr, .. } => {
                self.collect_passthrough_from_expr(param_name, expr, func, locals, results);
            }
            Expression::Binary { left, right, .. } => {
                self.collect_passthrough_from_expr(param_name, left, func, locals, results);
                self.collect_passthrough_from_expr(param_name, right, func, locals, results);
            }
            Expression::Index { object, index, .. } => {
                self.collect_passthrough_from_expr(param_name, object, func, locals, results);
                self.collect_passthrough_from_expr(param_name, index, func, locals, results);
            }
            Expression::FieldAccess { object, .. } => {
                self.collect_passthrough_from_expr(param_name, object, func, locals, results);
            }
            Expression::Tuple { elements, .. } => {
                for e in elements {
                    self.collect_passthrough_from_expr(param_name, e, func, locals, results);
                }
            }
            Expression::MacroInvocation { name, args, .. } => {
                let borrows_only = matches!(
                    name.as_str(),
                    "format"
                        | "println"
                        | "print"
                        | "eprintln"
                        | "eprint"
                        | "write"
                        | "writeln"
                        | "panic"
                        | "debug"
                        | "info"
                        | "warn"
                        | "error"
                        | "trace"
                        | "log"
                );
                if borrows_only {
                    for (i, arg) in args.iter().enumerate() {
                        if self.expr_is_identifier(arg, param_name) {
                            results.push((name.clone(), i, false, CalleeForm::Bare));
                        }
                        self.collect_passthrough_from_expr(param_name, arg, func, locals, results);
                    }
                } else {
                    for arg in args {
                        if self.expr_is_identifier(arg, param_name) {
                            results.push((name.clone(), 0, false, CalleeForm::Bare));
                        }
                        self.collect_passthrough_from_expr(param_name, arg, func, locals, results);
                    }
                }
            }
            _ => {}
        }
    }

    fn expr_collect_param_field_projection_formal_modes(
        &self,
        param_name: &str,
        param_type: &Type,
        expr: &Expression,
        registry: &SignatureRegistry,
        saw_projection: &mut bool,
        all_borrowed: &mut bool,
    ) {
        match expr {
            Expression::Call {
                function,
                arguments,
                ..
            } => {
                for (i, (_, arg)) in arguments.iter().enumerate() {
                    if self
                        .expr_is_non_copy_field_projection_from_param(param_name, param_type, arg)
                    {
                        *saw_projection = true;
                        if !self.call_expr_formal_borrows(function, i, registry) {
                            *all_borrowed = false;
                        }
                    }
                    self.expr_collect_param_field_projection_formal_modes(
                        param_name,
                        param_type,
                        arg,
                        registry,
                        saw_projection,
                        all_borrowed,
                    );
                }
            }
            Expression::MethodCall {
                object,
                method,
                arguments,
                ..
            } => {
                for (i, (_, arg)) in arguments.iter().enumerate() {
                    if self
                        .expr_is_non_copy_field_projection_from_param(param_name, param_type, arg)
                    {
                        *saw_projection = true;
                        let borrowed = self
                            .callee_of_method_call(object, method, registry)
                            .and_then(|sig| {
                                let idx = sig.arg_param_index(i);
                                sig.param_ownership.get(idx).copied()
                            })
                            .is_some_and(|m| {
                                matches!(m, OwnershipMode::Borrowed | OwnershipMode::MutBorrowed)
                            });
                        if !borrowed {
                            *all_borrowed = false;
                        }
                    }
                    self.expr_collect_param_field_projection_formal_modes(
                        param_name,
                        param_type,
                        arg,
                        registry,
                        saw_projection,
                        all_borrowed,
                    );
                }
            }
            Expression::FieldAccess { object, .. }
            | Expression::Index { object, .. }
            | Expression::Unary {
                operand: object, ..
            }
            | Expression::TryOp { expr: object, .. } => {
                self.expr_collect_param_field_projection_formal_modes(
                    param_name,
                    param_type,
                    object,
                    registry,
                    saw_projection,
                    all_borrowed,
                );
            }
            Expression::Binary { left, right, .. } => {
                self.expr_collect_param_field_projection_formal_modes(
                    param_name,
                    param_type,
                    left,
                    registry,
                    saw_projection,
                    all_borrowed,
                );
                self.expr_collect_param_field_projection_formal_modes(
                    param_name,
                    param_type,
                    right,
                    registry,
                    saw_projection,
                    all_borrowed,
                );
            }
            Expression::Block { statements, .. } => {
                self.collect_param_field_projection_formal_modes(
                    param_name,
                    param_type,
                    statements,
                    registry,
                    saw_projection,
                    all_borrowed,
                );
            }
            _ => {}
        }
    }

    fn call_expr_formal_borrows(
        &self,
        function: &Expression,
        arg_index: usize,
        registry: &SignatureRegistry,
    ) -> bool {
        let callee = match function {
            Expression::Identifier { name, .. } => {
                registry.function_of_bare_call(self.link_name(function, name), None)
            }
            Expression::FieldAccess { object, field, .. } => match &**object {
                Expression::Identifier { name: obj, .. } => {
                    registry.get_signature(&format!("{obj}::{field}"))
                }
                _ => None,
            }
            .or_else(|| registry.only_method_named(field)),
            _ => return false,
        };
        callee
            .and_then(|sig| {
                let idx = sig.arg_param_index(arg_index);
                sig.param_ownership.get(idx).copied()
            })
            .is_some_and(|m| matches!(m, OwnershipMode::Borrowed | OwnershipMode::MutBorrowed))
    }

    /// Module-level `string` params that only forward to a peer function which forwards back
    /// (e.g. `foo(x)` ↔ `bar(y)`) must keep owned `String` at call sites — stale
    /// `Borrowed`/`Reference(str)` from incomplete multipass must not win.
    pub(crate) fn module_string_in_mutual_recursion_owned_contract(
        &self,
        param_name: &str,
        func: &FunctionDecl<'ast>,
        registry: &SignatureRegistry,
    ) -> bool {
        let Some(ref tops) = self.top_level_functions else {
            return false;
        };

        let mut passthrough_calls: Vec<(String, usize, bool, CalleeForm)> = Vec::new();
        self.collect_passthrough_calls(param_name, &func.body, func, &mut passthrough_calls);

        for (callee_name, arg_pos, _is_field, form) in passthrough_calls {
            if form != CalleeForm::Bare {
                continue;
            }
            if callee_name == func.name {
                return true;
            }
            let Some(callee_decl) = tops.get(&callee_name) else {
                continue;
            };
            let Some(callee_param) = callee_decl.parameters.get(arg_pos) else {
                continue;
            };
            if !Self::is_windjammer_text_param_type(&callee_param.type_) {
                continue;
            }
            let mut back_calls: Vec<(String, usize, bool, CalleeForm)> = Vec::new();
            self.collect_passthrough_calls(
                &callee_param.name,
                &callee_decl.body,
                callee_decl,
                &mut back_calls,
            );
            if back_calls
                .iter()
                .any(|(name, _, _, form)| *form == CalleeForm::Bare && name == &func.name)
            {
                return true;
            }
            // Registry-backed one-hop: callee already converged to forward to us.
            let _ = registry;
        }
        false
    }
}
