/// String Parameter Optimization Analyzer
///
/// Phase 2 of the String Parameter Optimization plan:
/// Analyzes function bodies to determine if borrowed string parameters can safely
/// use `&str` instead of `&String`.
///
/// PROPER APPROACH (No String Matching!):
/// Instead of hard-coding method names, we analyze method signatures:
/// 1. Look up the method in the type registry
/// 2. Check if any parameter types are `&String` or `&T where T: Borrow<String>`
/// 3. If a parameter is passed to such a method → use &String (correctness)
/// 4. Otherwise → use &str (performance)
///
/// This is:
/// - Extensible: Works with custom methods automatically
/// - Maintainable: No hard-coded string lists
/// - Correct: Based on actual type system, not heuristics
///
/// PHASE 2 MVP: Conservative implementation - returns empty set (uses &String everywhere)
/// Full implementation requires:
/// 1. Method signature lookup in type registry
/// 2. AST traversal to find method calls
/// 3. Parameter flow analysis (which params are passed where)
use crate::analyzer::Analyzer;
use crate::parser::{Expression, FunctionDecl, Statement, Type};
use std::collections::HashSet;

use super::{stdlib_method_traits, SignatureRegistry};

mod asref_forwarding;
mod call_arg_uses;
mod concat_analysis;
mod map_get_key_uses;
mod string_runtime_modules;

impl<'ast> Analyzer<'ast> {
    /// Analyze all string parameters in a function and return the set that can use &str
    ///
    /// PHASE 3: Manual Override Support
    /// - Check for @str_ref decorator → force &str (developer promises it's safe)
    /// - Check for @string_ref decorator → force &String (developer wants conservative)
    ///
    /// THE PROPER WAY (Phase 2 full):
    /// - Traverse function body AST
    /// - For each method call, look up its signature in type registry
    /// - Check if any method parameter expects &String (not &str)
    /// - If parameter flows to such a method → must use &String
    /// - Otherwise → can safely use &str
    ///
    /// PHASE 2 FULL: Implement type-based analysis using signature registry
    /// Analyzes function body to determine which string parameters can safely use &str
    pub fn analyze_str_ref_optimizable_params(
        &self,
        func: &FunctionDecl,
        registry: &super::SignatureRegistry,
    ) -> HashSet<String> {
        // Extern functions use FFI types - never optimize their parameters
        if func.is_extern {
            return HashSet::new();
        }

        let mut optimizable = HashSet::new();

        for param in &func.parameters {
            // Only consider string parameters
            let is_string = matches!(param.type_, Type::String)
                || matches!(param.type_, Type::Custom(ref name) if name == "string");

            if !is_string {
                continue;
            }

            // Check for explicit decorators
            let has_str_ref = param.pins_str_ref();
            let has_string_ref = param.pins_string_ref();

            if has_str_ref {
                // PHASE 3: Developer explicitly requested &str
                // Trust the developer - they promise it's safe
                optimizable.insert(param.name.clone());
            } else if has_string_ref
                || self.is_mutated(&param.name, &func.body, registry, Some(&param.type_))
            {
                // &String requested (PHASE 3), or the formal is reassigned whole (`s = "x"`): `&mut String`, not `&str`
                // Don't optimize this parameter
                continue;
            } else {
                // Pub concat APIs keep owned `String` (`a + b` moves). Read-only
                // comparison helpers (`pattern == path`) demote to `&str` so loop
                // reuse can borrow (bug_loop_reuse_readonly_string_param / wj-glob).
                // Stored/Into builders are blocked later via is_stored / consumed checks.
                // Unused formals stay Owned — no body evidence for `&str`.
                if func.parent_type.is_none() && func.is_pub {
                    if self
                        .param_used_in_consuming_string_concat_expression(&param.name, &func.body)
                    {
                        continue;
                    }
                }
                if !func
                    .body
                    .iter()
                    .any(|stmt| self.statement_uses_identifier(&param.name, stmt))
                {
                    continue;
                }

                let needs_string_ref =
                    self.param_needs_string_ref(&param.name, &func.body, registry);

                // Module helpers: skip &str optimization when the param is returned,
                // forwarded as owned, or is a HashMap key helper (owned String API).
                if func.parent_type.is_none()
                    && !needs_string_ref
                    && self.module_param_blocks_str_ref_optimization(
                        &param.name,
                        &func.body,
                        registry,
                        func,
                    )
                {
                    continue;
                }

                // Runtime AsRef<&str> modules (`db.connect`, `env::var`, …): keep owned
                // WJ `string` + borrow at the call site — do not demote to `&str`.
                // Impl/trait methods (`load(path)` → `strings::len`) still demote so
                // multipass callers with `&str` formals can pass by borrow.
                if !needs_string_ref
                    && func.parent_type.is_none()
                    && self.param_only_forwarded_to_asref_str_runtime_modules(
                        &param.name,
                        &func.body,
                        func,
                    )
                {
                    continue;
                }

                // Qualified HashMap get-key-only params: prefer &str (Borrow) rather than
                // forcing owned String — avoids `&&str` when call sites already hold refs.
                if self.param_only_used_as_qualified_map_get_key(&param.name, &func.body, func) {
                    if !needs_string_ref && !self.is_stored(&param.name, &func.body, registry) {
                        optimizable.insert(param.name.clone());
                    }
                    continue;
                }

                if self.string_param_consumed_owned(&param.name, &func.body, registry) {
                    continue;
                }

                if self.is_stored(&param.name, &func.body, registry) {
                    continue;
                }

                // `let v = if c { CONST } else { param }`: the param becomes a branch value that
                // can reach an owned position; `&str` demotion would mix `&str` and `String`.
                // LHS of string `+` consumes the param (owned String), not &str.
                if self.param_is_string_concat_lhs(&param.name, &func.body) {
                    continue;
                }

                if !needs_string_ref {
                    if self.string_param_consumed_owned(&param.name, &func.body, registry) {
                        continue;
                    }
                    optimizable.insert(param.name.clone());
                }
            }
        }

        optimizable
    }

    /// Check if a parameter needs &String (passed to method that requires it)
    /// Recursively traverses the function body to find all usages
    pub(crate) fn param_needs_string_ref(
        &self,
        param_name: &str,
        body: &[&Statement],
        registry: &super::SignatureRegistry,
    ) -> bool {
        // Moved into a composite or returned as owned `String`. `&String` / `&str`
        // lowering would fight the store/return.
        if self.string_param_consumed_owned(param_name, body, registry) {
            return false;
        }
        for stmt in body {
            if self.statement_uses_param_in_string_ref_context(param_name, stmt, registry) {
                return true;
            }
        }
        false
    }

    /// Check if a statement uses the parameter in a context requiring &String or String (owned)
    pub(crate) fn statement_uses_param_in_string_ref_context(
        &self,
        param_name: &str,
        stmt: &Statement,
        registry: &super::SignatureRegistry,
    ) -> bool {
        match stmt {
            Statement::Expression { expr, .. } => {
                self.expr_uses_param_in_string_ref_context(param_name, expr, registry)
            }
            Statement::Let { value, .. } => {
                self.expr_uses_param_in_string_ref_context(param_name, value, registry)
            }
            // TDD FIX: Check for direct assignment to String fields
            // If `self.name = name` where self.name is String, parameter must be String (owned), not &str
            Statement::Assignment { target, value, .. } => {
                // Check if the value is our parameter (or & to our parameter)
                let value_is_param = self.expr_is_param_or_ref_to_param(param_name, value);

                if value_is_param {
                    // Check if target is a String field
                    // For simplicity, if assigning parameter directly to ANY field, be conservative
                    // and require &String (the codegen will handle owned String if needed)
                    // This prevents &str → String assignment errors
                    if matches!(target, Expression::FieldAccess { .. }) {
                        return true; // Assignment to field requires owned/&String, not &str
                    }
                }

                // Recursively check both target and value
                self.expr_uses_param_in_string_ref_context(param_name, target, registry)
                    || self.expr_uses_param_in_string_ref_context(param_name, value, registry)
            }
            Statement::If {
                condition,
                then_block,
                else_block,
                ..
            } => {
                self.expr_uses_param_in_string_ref_context(param_name, condition, registry)
                    || self.block_needs_string_ref(param_name, then_block, registry)
                    || else_block
                        .as_ref()
                        .map(|b| self.block_needs_string_ref(param_name, b, registry))
                        .unwrap_or(false)
            }
            Statement::While {
                condition, body, ..
            } => {
                self.expr_uses_param_in_string_ref_context(param_name, condition, registry)
                    || self.block_needs_string_ref(param_name, body, registry)
            }
            Statement::For { body, .. } => self.block_needs_string_ref(param_name, body, registry),
            Statement::Return {
                value: Some(expr), ..
            } => self.expr_uses_param_in_string_ref_context(param_name, expr, registry),
            Statement::Match { value, arms, .. } => {
                self.expr_uses_param_in_string_ref_context(param_name, value, registry)
                    || arms.iter().any(|arm| {
                        self.expr_uses_param_in_string_ref_context(param_name, arm.body, registry)
                    })
            }
            _ => false,
        }
    }

    /// Check if a block needs &String (block is Vec<&Statement>)
    pub(crate) fn block_needs_string_ref(
        &self,
        param_name: &str,
        block: &Vec<&Statement>,
        registry: &super::SignatureRegistry,
    ) -> bool {
        for stmt in block {
            if self.statement_uses_param_in_string_ref_context(param_name, stmt, registry) {
                return true;
            }
        }
        false
    }

    /// Check if an expression uses the parameter in a context requiring &String
    pub(crate) fn expr_uses_param_in_string_ref_context(
        &self,
        param_name: &str,
        expr: &Expression,
        registry: &super::SignatureRegistry,
    ) -> bool {
        match expr {
            // Check method calls: param.method() or something.method(&param)
            Expression::MethodCall {
                object,
                method,
                arguments,
                ..
            } => {
                // First check if any argument is our parameter (like items.contains(&id))
                for (idx, arg) in arguments.iter().enumerate() {
                    let arg_expr = &arg.1;

                    // Check if this argument is &param or param
                    if self.expr_is_param_or_ref_to_param(param_name, arg_expr) {
                        // CONSERVATIVE HEURISTIC: If parameter is passed to a method on self (e.g., self.log(message)),
                        // and we don't have signature information, conservatively assume owned String is needed.
                        // This handles transitive dependencies like info(message) → log(message) → push(message).
                        // Known read-only methods are excluded from this heuristic.
                        let is_self_method = match &**object {
                            Expression::Identifier { name, .. } => name == "self",
                            // Also handle self.field (e.g., self.data.insert(...))
                            Expression::FieldAccess { object: inner, .. } => {
                                matches!(&**inner, Expression::Identifier { name, .. } if name == "self")
                            }
                            _ => false,
                        };

                        // Self-method calls (self.log(message), self.data.insert(key, val)):
                        // If ownership analyzer determined the param as Borrowed, then the
                        // downstream method that receives it will also have its string param
                        // analyzed. Known problematic stdlib methods (contains, push, insert)
                        // are handled by special cases below.
                        // No extra conservative block needed for self methods.
                        let _ = is_self_method;

                        if super::stdlib_method_traits::method_is_slice_search_qualified(
                            method, None, registry,
                        ) && idx == 0
                        {
                            return true;
                        }

                        if crate::analyzer::Analyzer::method_call_argument_stores_owned_payload(
                            method,
                            None,
                            idx,
                            arguments.len(),
                            registry,
                        ) {
                            return true;
                        }

                        // HashMap/BTreeMap key methods take `&K`; codegen passes `key` directly
                        // when the parameter already generates as `&str`/`&String` — no &String
                        // requirement here (that caused circular &&str bugs).

                        // Check if this method expects &String or String (owned) for this parameter position.
                        // Static/type calls (`Quest::new`) must use qualified keys — bare `new`
                        // hits unrelated constructors in the registry.
                        // Module MethodCalls (`strings.substring(text, …)` after `use std::strings`)
                        // must use `{module}::{method}` — bare `substring` collides with WJ stubs
                        // that wrap `Reference(String)` and falsely force `&String` formals (P3.524).
                        let method_sig = if let Expression::Identifier { name, .. } = &**object {
                            if name.starts_with(|c: char| c.is_ascii_uppercase()) {
                                super::stdlib_method_traits::lookup_method_signature(
                                    method,
                                    Some(name.as_str()),
                                    registry,
                                )
                            } else if registry.has_runtime_std_module(name)
                                || registry
                                    .get_signature(&format!("{name}::{method}"))
                                    .is_some()
                            {
                                registry.get_signature(&format!("{name}::{method}"))
                            } else {
                                None
                            }
                        } else {
                            None
                        }
                        .or_else(|| {
                            // Only fall back to bare/suffix lookup when the receiver is not an
                            // imported runtime module path (those are free-fn keys).
                            match &**object {
                                Expression::Identifier { name, .. }
                                    if registry.has_runtime_std_module(name)
                                        || crate::codegen::rust::stdlib_method_traits::is_runtime_std_module(
                                            name,
                                        ) =>
                                {
                                    None
                                }
                                _ => registry.lookup_method(method),
                            }
                        });

                        if let Some(sig) = method_sig {
                            if let Some(param_type) = sig.param_type_for_arg(idx) {
                                if self.type_is_string_ref_not_str(param_type) {
                                    return true;
                                }
                                if self.is_windjammer_string_param_type(param_type) {
                                    if self.callee_string_param_uses_rust_string_ref(
                                        sig, idx, param_type, method,
                                    ) {
                                        return true;
                                    }
                                    continue;
                                }
                                if self.type_is_owned_string(param_type) {
                                    return true;
                                }
                            }
                        }
                    }

                    // Recursively check argument expressions
                    if self.expr_uses_param_in_string_ref_context(param_name, arg_expr, registry) {
                        return true;
                    }
                }

                // param.method() — receiver (`self`) requirements are handled by
                // ownership inference, not string-ref analysis. Do not scan other
                // parameters on the callee (e.g. `inv.has(id)` must not mark `inv`
                // as &String because `id` needs &String).
                if let Expression::Identifier { name, .. } = &**object {
                    let _ = (name, method);
                }

                false
            }
            // Check function calls: function(&param)
            Expression::Call {
                function,
                arguments,
                ..
            } => {
                // Type::method(...) calls (parsed as Call(FieldAccess)) — signature-driven.
                if let Expression::FieldAccess { object, field, .. } = &**function {
                    let qualified = if let Expression::Identifier { name, .. } = &**object {
                        Some(format!("{}::{}", name, field))
                    } else {
                        None
                    };
                    if let Some(ref qname) = qualified {
                        if let Some(sig) = registry.get_signature(qname) {
                            for (i, arg) in arguments.iter().enumerate() {
                                let arg_expr = &arg.1;
                                if self.expr_is_param_or_ref_to_param(param_name, arg_expr) {
                                    if let Some(param_type) = sig.param_type_for_arg(i) {
                                        if self.type_is_string_ref_not_str(param_type) {
                                            return true;
                                        }
                                        if self.is_windjammer_string_param_type(param_type) {
                                            if self.callee_string_param_uses_rust_string_ref(
                                                sig, i, param_type, field,
                                            ) {
                                                return true;
                                            }
                                            continue;
                                        }
                                        if self.type_is_owned_string(param_type) {
                                            return true;
                                        }
                                    }
                                }
                                if self.expr_uses_param_in_string_ref_context(
                                    param_name, arg_expr, registry,
                                ) {
                                    return true;
                                }
                            }
                        }
                    }
                }

                if let Expression::Identifier { name: fn_name, .. } = &**function {
                    // Enum variants (Some, None, Ok, Err, MyEnum::Variant) consume
                    // their arguments. Detect enum variants vs module-qualified fn
                    // calls: enum variants have an uppercase final component.
                    let is_enum_variant =
                        crate::type_classification::is_option_result_constructor(fn_name)
                            || crate::type_classification::is_enum_variant_constructor_path(
                                fn_name,
                            );

                    if is_enum_variant {
                        for arg in arguments.iter() {
                            let arg_expr = &arg.1;
                            if self.expr_is_param_or_ref_to_param(param_name, arg_expr) {
                                return true;
                            }
                        }
                    }

                    if let Some(sig) = registry.get_signature(fn_name) {
                        // Extern fns: codegen wraps string args in
                        // string_to_ffi(.to_string()), so &str is always safe
                        if !sig.is_extern {
                            for (i, arg) in arguments.iter().enumerate() {
                                let arg_expr = &arg.1;
                                if self.expr_is_param_or_ref_to_param(param_name, arg_expr) {
                                    if let Some(param_type) = sig.param_type_for_arg(i) {
                                        if self.type_is_string_ref_not_str(param_type) {
                                            return true;
                                        }
                                        if self.is_windjammer_string_param_type(param_type) {
                                            if self.callee_string_param_uses_rust_string_ref(
                                                sig, i, param_type, fn_name,
                                            ) {
                                                return true;
                                            }
                                            continue;
                                        }
                                        if self.type_is_owned_string(param_type) {
                                            return true;
                                        }
                                    }
                                }
                                if self.expr_uses_param_in_string_ref_context(
                                    param_name, arg_expr, registry,
                                ) {
                                    return true;
                                }
                            }
                        }
                    } else {
                        // Signature not in registry (extern fns, other Windjammer fns).
                        // Safe to use &str because:
                        // - Extern fns: codegen wraps string args in string_to_ffi(.to_string()),
                        //   which works with both &str and &String
                        // - Other Windjammer fns: their borrowed string params will also be &str
                        // - Known problematic stdlib methods (contains, push, insert) are
                        //   handled by special cases above
                        // Still recursively check sub-expressions for other patterns.
                        for arg in arguments.iter() {
                            let arg_expr = &arg.1;
                            if self.expr_uses_param_in_string_ref_context(
                                param_name, arg_expr, registry,
                            ) {
                                return true;
                            }
                        }
                    }
                }
                false
            }
            // Check binary operations (comparisons, string concatenation, etc.)
            Expression::Binary {
                left, right, op, ..
            } => {
                // NOTE: LHS of string `+` needs owned String, not &String.
                // That is NOT a "&String context" — it is an owned context.
                // Handled by `param_is_string_concat_lhs` which blocks
                // str_ref optimization AND keeps ownership Owned.
                let _ = op;

                // Recursively check both sides
                self.expr_uses_param_in_string_ref_context(param_name, left, registry)
                    || self.expr_uses_param_in_string_ref_context(param_name, right, registry)
            }
            // Check unary operations
            Expression::Unary { operand, .. } => {
                self.expr_uses_param_in_string_ref_context(param_name, operand, registry)
            }
            // Check field access
            Expression::FieldAccess { object, .. } => {
                self.expr_uses_param_in_string_ref_context(param_name, object, registry)
            }
            // Check blocks
            Expression::Block { statements, .. } => {
                self.param_needs_string_ref(param_name, statements, registry)
            }
            // Struct literal: `User { name }` into a `string` field coerces at codegen — still &str at API.
            Expression::StructLiteral { name, fields, .. } => {
                for (field_name, field_value) in fields {
                    if self.expr_is_param_or_ref_to_param(param_name, field_value) {
                        if self.struct_field_is_text_type(name, field_name) {
                            continue;
                        }
                        return true;
                    }
                    // Recursively check the field value
                    if self.expr_uses_param_in_string_ref_context(param_name, field_value, registry)
                    {
                        return true;
                    }
                }
                false
            }
            // Check tuple expressions: (name, value) where tuple might be stored
            // This handles cases like relationships.push((npc, delta)) where npc must be owned String
            Expression::Tuple { elements, .. } => {
                for element in elements {
                    // Check if any element is our parameter
                    if self.expr_is_param_or_ref_to_param(param_name, element) {
                        // Conservative: If parameter is used in tuple, assume String (owned) is needed
                        // Tuples used in push/assign contexts require owned values
                        return true;
                    }
                    // Recursively check each element
                    if self.expr_uses_param_in_string_ref_context(param_name, element, registry) {
                        return true;
                    }
                }
                false
            }
            // Macros that consume their arguments (vec![], assert_eq![], etc.)
            // need owned values. Formatting macros (format!, println!, etc.)
            // only borrow, so &str is fine for those.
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
                    for arg in args {
                        if self.expr_uses_param_in_string_ref_context(param_name, arg, registry) {
                            return true;
                        }
                    }
                    false
                } else {
                    for arg in args {
                        if self.expr_is_param_or_ref_to_param(param_name, arg) {
                            return true;
                        }
                        if self.expr_uses_param_in_string_ref_context(param_name, arg, registry) {
                            return true;
                        }
                    }
                    false
                }
            }
            // Array literals [param, ...] also consume elements as owned values
            Expression::Array { elements, .. } => {
                for element in elements {
                    if self.expr_is_param_or_ref_to_param(param_name, element) {
                        return true;
                    }
                    if self.expr_uses_param_in_string_ref_context(param_name, element, registry) {
                        return true;
                    }
                }
                false
            }
            // Identifiers by themselves don't require &String (only when passed to methods)
            Expression::Identifier { .. } => false,
            // Other expressions
            _ => false,
        }
    }

    /// Check if an expression is the parameter or &parameter
    pub(crate) fn expr_is_param_or_ref_to_param(
        &self,
        param_name: &str,
        expr: &Expression,
    ) -> bool {
        match expr {
            Expression::Identifier { name, .. } => name == param_name,
            Expression::Unary {
                op: crate::parser::UnaryOp::Ref,
                operand,
                ..
            } => {
                if let Expression::Identifier { name, .. } = &**operand {
                    name == param_name
                } else {
                    false
                }
            }
            // TDD FIX: Detect param.clone() and param.method() patterns
            // When a parameter is used in a struct literal like `Asset { name: name.clone() }`,
            // we need to detect that `name` is being used even though it's wrapped in .clone()
            Expression::MethodCall { object, .. } => {
                // Check if the method is being called on our parameter
                self.expr_is_param_or_ref_to_param(param_name, object)
            }
            _ => false,
        }
    }

    fn expr_asref_runtime_forward(
        &self,
        param_name: &str,
        expr: &Expression,
        saw: &mut bool,
        func: &FunctionDecl,
    ) -> bool {
        // Scanned runtime modules (`strings`, `std::db::connect`) or typed receivers
        // (`client: Connection`) — never a variable-name list (`conn`) or `db::` substring.
        let receiver_ok = |name: &str| {
            crate::codegen::rust::stdlib_method_traits::callee_path_is_runtime_std(name)
                || func.parameters.iter().any(|p| {
                    p.name == name
                        && crate::codegen::rust::stdlib_method_traits::type_is_runtime_asref_receiver(
                            &p.type_,
                        )
                })
        };
        let arg_is_param = |arg: &Expression| {
            matches!(arg, Expression::Identifier { name, .. } if name == param_name)
                || matches!(
                    arg,
                    Expression::Unary {
                        op: crate::parser::UnaryOp::Ref,
                        operand,
                        ..
                    } if matches!(&**operand, Expression::Identifier { name, .. } if name == param_name)
                )
        };
        match expr {
            Expression::MethodCall {
                object, arguments, ..
            } => {
                for (_, arg) in arguments {
                    if arg_is_param(arg) {
                        *saw = true;
                        let recv_ok = match &**object {
                            Expression::Identifier { name, .. } => receiver_ok(name),
                            _ => true,
                        };
                        if !recv_ok {
                            return false;
                        }
                    } else if !self.expr_asref_runtime_forward(param_name, arg, saw, func) {
                        return false;
                    }
                }
                self.expr_asref_runtime_forward(param_name, object, saw, func)
            }
            Expression::Call {
                function,
                arguments,
                ..
            } => {
                for (_, arg) in arguments {
                    if arg_is_param(arg) {
                        *saw = true;
                        let ok = match &**function {
                            Expression::FieldAccess { object, .. } => matches!(
                                &**object,
                                Expression::Identifier { name, .. } if receiver_ok(name)
                            ),
                            Expression::Identifier { name, .. } => receiver_ok(name),
                            _ => false,
                        };
                        if !ok {
                            return false;
                        }
                    } else if !self.expr_asref_runtime_forward(param_name, arg, saw, func) {
                        return false;
                    }
                }
                self.expr_asref_runtime_forward(param_name, function, saw, func)
            }
            Expression::Identifier { name, .. } if name == param_name => false,
            Expression::Binary { left, right, .. } => {
                self.expr_asref_runtime_forward(param_name, left, saw, func)
                    && self.expr_asref_runtime_forward(param_name, right, saw, func)
            }
            Expression::Unary { operand, .. }
            | Expression::FieldAccess {
                object: operand, ..
            }
            | Expression::TryOp { expr: operand, .. }
            | Expression::Await { expr: operand, .. }
            | Expression::Cast { expr: operand, .. } => {
                self.expr_asref_runtime_forward(param_name, operand, saw, func)
            }
            Expression::Block { statements, .. } => statements
                .iter()
                .all(|s| self.statement_asref_runtime_forward(param_name, s, saw, func)),
            Expression::StructLiteral { fields, .. } => {
                // Constructing owned values from the param is not an AsRef forward.
                !fields
                    .iter()
                    .any(|(_, e)| self.expr_mentions_param(param_name, e))
            }
            Expression::MacroInvocation { args, .. } => {
                // `vec![tenant]` needs owned String — not an AsRef-only forward.
                !args.iter().any(|a| self.expr_mentions_param(param_name, a))
            }
            _ => true,
        }
    }

    fn expr_forwards_param_as_owned_pass_through(
        &self,
        param_name: &str,
        expr: &Expression,
        registry: &super::SignatureRegistry,
        func: &FunctionDecl,
    ) -> bool {
        match expr {
            Expression::MethodCall {
                object,
                method,
                arguments,
                ..
            } => {
                for (i, (_, arg)) in arguments.iter().enumerate() {
                    if !self.expr_is_param_or_ref_to_param(param_name, arg) {
                        continue;
                    }
                    let method_key = self.qualified_method_registry_key(object, method, func);
                    let sig = registry
                        .lookup_method(&method_key)
                        .or_else(|| registry.get_signature(&method_key));
                    if let Some(sig) = sig {
                        let pidx = if sig.has_self_receiver { i + 1 } else { i };
                        if matches!(
                            sig.param_ownership.get(pidx),
                            Some(super::OwnershipMode::Owned)
                        ) {
                            return true;
                        }
                    }
                }
                self.expr_forwards_param_as_owned_pass_through(param_name, object, registry, func)
                // `f(slug).len()`
            }
            Expression::Call {
                function,
                arguments,
                ..
            } => arguments.iter().any(|(_, arg)| {
                if !self.expr_is_param_or_ref_to_param(param_name, arg) {
                    return self.expr_forwards_param_as_owned_pass_through(
                        param_name, arg, registry, func,
                    );
                }
                if self.call_expr_is_string_runtime(function) {
                    return false;
                }
                if let Expression::Identifier { name, .. } = &**function {
                    if matches!(name.as_str(), "println" | "print" | "eprintln" | "eprint") {
                        return false;
                    }
                    if let Some(sig) = self
                        .imported_free_function(registry, name)
                        .or_else(|| registry.get_signature(name))
                    {
                        let pidx = arguments
                            .iter()
                            .position(|(_, a)| self.expr_is_param_or_ref_to_param(param_name, a))
                            .unwrap_or(0);
                        return matches!(
                            sig.param_ownership.get(pidx),
                            Some(super::OwnershipMode::Owned)
                        );
                    }
                    // Same-module callee not registered yet — do not guess Owned.
                    // Guessing Owned blocks Phase-2 `&str`/`&String` demotion for
                    // readonly / passthrough formals (string_literal / phase2 tests).
                    return false;
                }
                false
            }),
            Expression::StructLiteral { fields, .. } => fields.iter().any(|(_, value)| {
                self.expr_forwards_param_as_owned_pass_through(param_name, value, registry, func)
            }),
            Expression::Tuple { elements, .. } | Expression::Array { elements, .. } => {
                elements.iter().any(|elem| {
                    self.expr_forwards_param_as_owned_pass_through(param_name, elem, registry, func)
                })
            }
            Expression::Binary { left, right, .. } => {
                self.expr_forwards_param_as_owned_pass_through(param_name, left, registry, func)
                    || self.expr_forwards_param_as_owned_pass_through(
                        param_name, right, registry, func,
                    )
            }
            Expression::Unary { operand, .. }
            | Expression::FieldAccess {
                object: operand, ..
            }
            | Expression::TryOp { expr: operand, .. }
            | Expression::Await { expr: operand, .. }
            | Expression::Cast { expr: operand, .. } => {
                self.expr_forwards_param_as_owned_pass_through(param_name, operand, registry, func)
            }
            Expression::Block { statements, .. } => statements.iter().any(|s| {
                self.statement_forwards_param_as_owned_pass_through(param_name, s, registry, func)
            }),
            _ => false,
        }
    }

    /// Windjammer Phase-2 `&str` parameter (Reference(Custom("str"))).
    fn is_phase2_str_ref_param_type(&self, ty: &Type) -> bool {
        matches!(
            ty,
            Type::Reference(inner) if matches!(&**inner, Type::Custom(s) if s == "str")
        )
    }

    /// Check if a type is &String (not &str)
    /// This is the key distinction for the optimization
    pub(crate) fn type_is_string_ref_not_str(&self, ty: &Type) -> bool {
        match ty {
            Type::Reference(inner) => match &**inner {
                Type::String => true,
                Type::Custom(name) if name == "string" => true,
                _ => false,
            },
            _ => false,
        }
    }

    /// Windjammer `string` parameters (including registry stubs before &str lowering).
    pub(crate) fn is_windjammer_string_param_type(&self, ty: &Type) -> bool {
        matches!(ty, Type::String)
            || matches!(ty, Type::Custom(name) if name == "string")
            || matches!(
                ty,
                Type::Reference(inner)
                    if matches!(&**inner, Type::Custom(s) if s == "str")
            )
    }

    /// Check if a type is owned String (not &str, not &String)
    /// Used to detect when parameters are passed to functions expecting owned String
    pub(crate) fn type_is_owned_string(&self, ty: &Type) -> bool {
        matches!(ty, Type::String) || matches!(ty, Type::Custom(name) if name == "string")
    }

    /// Module-level plain `string` params stay owned when only forwarded to
    /// non-string-runtime callees (collections, domain helpers, etc.).
    #[allow(dead_code)]
    fn module_param_keeps_owned_string_api(
        &self,
        param_name: &str,
        body: &[&Statement],
        _registry: &SignatureRegistry,
    ) -> bool {
        for stmt in body {
            if self.statement_uses_param_in_string_runtime_module(param_name, stmt) {
                return false;
            }
        }
        true
    }
}
