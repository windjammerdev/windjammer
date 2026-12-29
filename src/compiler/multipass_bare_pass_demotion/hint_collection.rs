//! Collect bare-pass hints from callers and apply them to the callee signature.

use super::callee_binding_probe::{
    callee_owned_text_builder_stores_payload, callee_pub_owned_formal_skip_bare_pass,
    find_function_body_for_registry_key, param_whole_binding_returned,
};
use super::field_moves::{
    param_for_in_moves_element_fields, param_has_consuming_field_or_index_move,
};
use super::hard_owned_forwarding::{
    param_forwarded_bare_into_hard_owned_callee, param_forwards_fields_in_call_args_only,
};
use super::owned_callee_forwarding::param_used_only_as_match_scrutinee;
use super::param_usage::{param_moved_into_let_binding, param_stored_in_struct_literal};
use super::HardOwnedCache;
use crate::analyzer::{FunctionSignature, OwnershipMode, SignatureRegistry};
use crate::parser::{Expression, Item, Program, Statement, Type};
use std::collections::{BTreeSet, HashMap, HashSet};

/// The names a caller's plain call `f(..)` can mean (C3 lexical scope): its module's own top-level functions,
/// the names it imports by `use`, and the bindings of the function the call is in.
pub(super) struct CallerScope {
    module_path: Vec<String>,
    own_functions: HashSet<String>,
    imports: HashMap<String, String>,
    locals: BTreeSet<String>,
}

impl CallerScope {
    fn of_program(program: &Program, module_path: &[String]) -> Self {
        let own_functions = program
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Function { decl, .. } => Some(decl.name.clone()),
                _ => None,
            })
            .collect();
        CallerScope {
            module_path: module_path.to_vec(),
            own_functions,
            imports: crate::parser::use_imports::imported_paths(&program.items),
            locals: BTreeSet::new(),
        }
    }

    fn in_function(&mut self, decl: &crate::parser::FunctionDecl) {
        self.locals = decl.parameters.iter().map(|p| p.name.clone()).collect();
        callable_let_names(&decl.body, &mut self.locals);
    }

    /// The registry key of the free function the plain call `name(..)` calls, when the caller's scope names one:
    /// its module's own declaration or the declaration it imports. `None` when neither is registered (a glob
    /// import, the prelude, a name the registry does not hold): every homonym key stays a candidate then.
    fn declared_callee_key(&self, registry: &SignatureRegistry, name: &str) -> Option<String> {
        if self.own_functions.contains(name) {
            if self.module_path.is_empty() {
                return registry.get_signature(name).map(|_| name.to_string());
            }
            let scoped = format!("{}::{name}", self.module_path.join("::"));
            return registry.imported_free_function(&scoped).map(|(key, _)| key);
        }
        let path = self.imports.get(name)?;
        registry.imported_free_function(path).map(|(key, _)| key)
    }

    /// Whether the plain call `name(..)` can call the function under `key`. A local binding of the name (a
    /// closure, a parameter) is what the call calls, so no registered function is. Otherwise, when the scope
    /// names a declaration, only its keys qualify, and the bare key only when it holds that same declaration
    /// (the bare key is last-writer-wins across modules).
    fn admits(&self, registry: &SignatureRegistry, name: &str, key: &str) -> bool {
        if name.contains("::") {
            return true;
        }
        if self.locals.contains(name) {
            return false;
        }
        let Some(declared) = self.declared_callee_key(registry, name) else {
            return true;
        };
        let unprefixed = |k: &str| k.strip_prefix("crate::").unwrap_or(k).to_string();
        if unprefixed(key) == unprefixed(&declared) {
            return true;
        }
        if key != name {
            return false;
        }
        match (
            registry.get_signature(key),
            registry.get_signature(&declared),
        ) {
            (Some(bare), Some(own)) => bare.declares_same_function(own),
            _ => false,
        }
    }
}

/// The `let` bindings in `stmts` (and the blocks nested in them) that hold a callable value: a closure or another
/// function (`let fail = |..| ..`, `let fail = report`). `let width = width(items)` binds a value, not a callable.
fn callable_let_names(stmts: &[&Statement], out: &mut BTreeSet<String>) {
    for stmt in stmts {
        match stmt {
            Statement::Let {
                pattern,
                value,
                else_block,
                ..
            } => {
                if let crate::parser::Pattern::Identifier(name)
                | crate::parser::Pattern::MutBinding(name) = pattern
                {
                    if matches!(
                        value,
                        Expression::Closure { .. } | Expression::Identifier { .. }
                    ) {
                        out.insert(name.clone());
                    }
                }
                callable_let_names_in_expr(value, out);
                if let Some(b) = else_block {
                    callable_let_names(b, out);
                }
            }
            Statement::Expression { expr, .. }
            | Statement::Return {
                value: Some(expr), ..
            } => callable_let_names_in_expr(expr, out),
            Statement::If {
                then_block,
                else_block,
                ..
            } => {
                callable_let_names(then_block, out);
                if let Some(b) = else_block {
                    callable_let_names(b, out);
                }
            }
            Statement::While { body, .. } | Statement::For { body, .. } => {
                callable_let_names(body, out);
            }
            Statement::Match { arms, .. } => {
                for arm in arms {
                    callable_let_names_in_expr(arm.body, out);
                }
            }
            _ => {}
        }
    }
}

fn callable_let_names_in_expr(expr: &Expression, out: &mut BTreeSet<String>) {
    if let Expression::Block { statements, .. } = expr {
        callable_let_names(statements, out);
    }
}

pub(super) fn collect_bare_pass_hints(
    program: &Program,
    module_path: &[String],
    programs: &[&Program],
    registry: &SignatureRegistry,
    copy_types: &std::collections::HashSet<String>,
    hints: &mut Vec<(String, usize, OwnershipMode)>,
) {
    let mut scope = CallerScope::of_program(program, module_path);
    for item in &program.items {
        let Item::Function { decl, .. } = item else {
            continue;
        };
        scope.in_function(decl);
        walk_statements_for_calls(&decl.body, programs, registry, copy_types, &scope, hints);
    }
    for item in &program.items {
        let Item::Impl { block, .. } = item else {
            continue;
        };
        for method in &block.functions {
            scope.in_function(method);
            walk_statements_for_calls(&method.body, programs, registry, copy_types, &scope, hints);
        }
    }
}

fn walk_statements_for_calls<'ast>(
    stmts: &[&'ast Statement<'ast>],
    programs: &[&Program],
    registry: &SignatureRegistry,
    copy_types: &std::collections::HashSet<String>,
    scope: &CallerScope,
    hints: &mut Vec<(String, usize, OwnershipMode)>,
) {
    for stmt in stmts {
        match stmt {
            Statement::Expression { expr, .. }
            | Statement::Return {
                value: Some(expr), ..
            } => visit_expr_for_calls(expr, programs, registry, copy_types, scope, hints),
            Statement::Let {
                value, else_block, ..
            } => {
                visit_expr_for_calls(value, programs, registry, copy_types, scope, hints);
                if let Some(b) = else_block {
                    walk_statements_for_calls(b, programs, registry, copy_types, scope, hints);
                }
            }
            Statement::If {
                then_block,
                else_block,
                condition,
                ..
            } => {
                visit_expr_for_calls(condition, programs, registry, copy_types, scope, hints);
                walk_statements_for_calls(then_block, programs, registry, copy_types, scope, hints);
                if let Some(b) = else_block {
                    walk_statements_for_calls(b, programs, registry, copy_types, scope, hints);
                }
            }
            Statement::While {
                body, condition, ..
            } => {
                visit_expr_for_calls(condition, programs, registry, copy_types, scope, hints);
                walk_statements_for_calls(body, programs, registry, copy_types, scope, hints);
            }
            Statement::For { body, iterable, .. } => {
                visit_expr_for_calls(iterable, programs, registry, copy_types, scope, hints);
                walk_statements_for_calls(body, programs, registry, copy_types, scope, hints);
            }
            // `store = put_version(store, …)` assignment call sites must participate
            // in bare-pass hints (otherwise consume-rebinding callees are missed).
            Statement::Assignment { value, .. } => {
                visit_expr_for_calls(value, programs, registry, copy_types, scope, hints);
            }
            Statement::Match { value, arms, .. } => {
                visit_expr_for_calls(value, programs, registry, copy_types, scope, hints);
                for arm in arms {
                    visit_expr_for_calls(arm.body, programs, registry, copy_types, scope, hints);
                }
            }
            _ => {}
        }
    }
}

fn visit_expr_for_calls(
    expr: &Expression,
    programs: &[&Program],
    registry: &SignatureRegistry,
    copy_types: &std::collections::HashSet<String>,
    scope: &CallerScope,
    hints: &mut Vec<(String, usize, OwnershipMode)>,
) {
    match expr {
        Expression::Call {
            function,
            arguments,
            ..
        } => {
            record_bare_pass_call_hints(function, arguments, registry, copy_types, scope, hints);
            visit_expr_for_calls(function, programs, registry, copy_types, scope, hints);
            for (_, arg) in arguments {
                visit_expr_for_calls(arg, programs, registry, copy_types, scope, hints);
            }
        }
        Expression::MethodCall {
            object, arguments, ..
        } => {
            visit_expr_for_calls(object, programs, registry, copy_types, scope, hints);
            for (_, arg) in arguments {
                visit_expr_for_calls(arg, programs, registry, copy_types, scope, hints);
            }
        }
        Expression::Block { statements, .. } => {
            walk_statements_for_calls(statements, programs, registry, copy_types, scope, hints);
        }
        Expression::Binary { left, right, .. } => {
            visit_expr_for_calls(left, programs, registry, copy_types, scope, hints);
            visit_expr_for_calls(right, programs, registry, copy_types, scope, hints);
        }
        Expression::Unary { operand, .. }
        | Expression::FieldAccess {
            object: operand, ..
        }
        | Expression::Index {
            object: operand, ..
        }
        | Expression::TryOp { expr: operand, .. }
        | Expression::Await { expr: operand, .. }
        | Expression::Cast { expr: operand, .. } => {
            visit_expr_for_calls(operand, programs, registry, copy_types, scope, hints);
        }
        Expression::Array { elements, .. } | Expression::Tuple { elements, .. } => {
            for elem in elements {
                visit_expr_for_calls(elem, programs, registry, copy_types, scope, hints);
            }
        }
        _ => {}
    }
}

fn record_bare_pass_call_hints<'ast>(
    function: &'ast Expression<'ast>,
    arguments: &[(Option<String>, &'ast Expression<'ast>)],
    registry: &SignatureRegistry,
    _copy_types: &std::collections::HashSet<String>,
    scope: &CallerScope,
    hints: &mut Vec<(String, usize, OwnershipMode)>,
) {
    let Some(callee_name) = callee_name_from_expr(function) else {
        return;
    };
    for key in callee_registry_keys(&callee_name, registry) {
        let Some(sig) = registry.get_signature(&key) else {
            continue;
        };
        if !plain_call_may_name(registry, &callee_name, &key, sig)
            || !scope.admits(registry, &callee_name, &key)
        {
            continue;
        }
        for (i, (_, arg)) in arguments.iter().enumerate() {
            if !is_bare_binding_pass(arg) {
                continue;
            }
            let pidx = sig.arg_param_index(i);
            let formal_ty = sig
                .formal_param_types
                .get(pidx)
                .or_else(|| sig.param_types.get(pidx));
            let Some(formal_ty) = formal_ty else {
                continue;
            };
            if matches!(
                sig.param_ownership.get(pidx),
                Some(OwnershipMode::Borrowed | OwnershipMode::MutBorrowed)
            ) {
                continue;
            }
            let Some(mode) = bare_pass_target_ownership(formal_ty) else {
                continue;
            };
            hints.push((key.clone(), pidx, mode));
        }
    }
}

/// Whether the plain call `callee_name(..)` can call the function registered under `key`, by its declaration.
///
/// `callee_lookup_keys` matches every key ending in `::callee_name`, which includes the methods of every type
/// (`Holder::fail` for a call `fail(what, n)`). A plain call never calls a method: its arguments do not line up
/// with a method's formals (argument `i` would be applied to formal `i + 1`), so a hint recorded there rewrote
/// another function's parameter mode. A bare name also never calls a type's associated function or a trait's
/// static function, which are called as `Type::f(..)`.
fn plain_call_may_name(
    registry: &SignatureRegistry,
    callee_name: &str,
    key: &str,
    sig: &FunctionSignature,
) -> bool {
    if sig.has_self_receiver {
        return false;
    }
    if callee_name.contains("::") {
        return true;
    }
    let type_member = match key.rsplit_once("::") {
        Some((owner, leaf)) => {
            let owner_leaf = owner.rsplit("::").next().unwrap_or(owner);
            format!("{owner_leaf}::{leaf}")
        }
        None => return true,
    };
    !registry.is_inherent_method_key(&type_member)
        && !registry.is_trait_impl_method_key(key)
        && !registry.is_trait_method_key(key)
}

pub(super) fn callee_name_from_expr(function: &Expression) -> Option<String> {
    match function {
        Expression::Identifier { name, .. } => Some(name.clone()),
        Expression::FieldAccess { object, field, .. } => {
            let base = callee_name_from_expr(object)?;
            Some(format!("{base}::{field}"))
        }
        _ => None,
    }
}

pub(super) fn callee_registry_keys(callee_name: &str, registry: &SignatureRegistry) -> Vec<String> {
    registry.callee_lookup_keys(callee_name)
}

fn is_bare_binding_pass(expr: &Expression) -> bool {
    // Literals are not bindings — treating `"lit"` as a bare pass wrongly demotes
    // owned pub `string` formals (P3.264 overlay_row / append_overlay_row).
    matches!(expr, Expression::Identifier { .. })
}

/// Text and collections take a shared-borrow hint. User types take none: a guess of `&mut T` for any bare
/// pass reached the solver through OWN-CALL-FORMAL and contradicted the callee's own mode (convergence O4).
fn bare_pass_target_ownership(formal_ty: &Type) -> Option<OwnershipMode> {
    let shared = crate::codegen::rust::types::is_windjammer_text_type(formal_ty)
        || is_vec_container_type(formal_ty);
    shared.then_some(OwnershipMode::Borrowed)
}

pub(super) fn is_copy_formal_name(
    name: &str,
    copy_types: &std::collections::HashSet<String>,
) -> bool {
    let base = name.split("::").last().unwrap_or(name);
    copy_types.contains(name)
        || copy_types.contains(base)
        || crate::type_classification::is_copy_primitive(base)
        || crate::type_classification::is_known_copy_aggregate(base)
}

pub(super) fn is_vec_container_type(ty: &Type) -> bool {
    matches!(ty, Type::Vec(_))
        || matches!(ty, Type::Parameterized(name, _) if name == "Vec")
        || matches!(ty, Type::Custom(name) if name.split('<').next() == Some("Vec"))
}

pub(super) fn apply_bare_pass_hint(
    registry: &mut SignatureRegistry,
    key: &str,
    param_idx: usize,
    mode: OwnershipMode,
) {
    let Some(mut sig) = registry.get_signature(key).cloned() else {
        return;
    };
    // Extern FFI boundaries stay owned (see bare_pass_hint_should_skip).
    if sig.is_extern {
        return;
    }
    if sig.param_ownership.is_empty() {
        let n = sig.formal_param_types.len().max(sig.param_types.len());
        sig.param_ownership = vec![OwnershipMode::Owned; n];
    }
    if matches!(
        sig.param_ownership.get(param_idx),
        Some(OwnershipMode::Borrowed | OwnershipMode::MutBorrowed)
    ) {
        return;
    }
    if sig.param_ownership.len() <= param_idx {
        return;
    }
    sig.param_ownership[param_idx] = mode;
    let n = sig.param_ownership.len();
    let mut ref_flags = sig
        .emitted_rust_ref_params
        .clone()
        .unwrap_or_else(|| vec![false; n]);
    if ref_flags.len() < n {
        ref_flags.resize(n, false);
    }
    ref_flags[param_idx] = matches!(mode, OwnershipMode::Borrowed);
    sig.emitted_rust_ref_params = Some(ref_flags);
    wrap_param_type_for_borrow(&mut sig, param_idx, mode);
    registry.signatures.insert(key.to_string(), sig.clone());
    if let Some(bare) = key.rsplit("::").next() {
        if bare != key && registry.signatures.contains_key(bare) {
            registry.signatures.insert(bare.to_string(), sig);
        }
    }
}

fn wrap_param_type_for_borrow(sig: &mut FunctionSignature, param_idx: usize, mode: OwnershipMode) {
    let bare = sig
        .formal_param_types
        .get(param_idx)
        .cloned()
        .or_else(|| sig.param_types.get(param_idx).cloned());
    let Some(bare) = bare else {
        return;
    };
    let wrapped = match mode {
        OwnershipMode::Borrowed if crate::codegen::rust::types::is_windjammer_text_type(&bare) => {
            Type::Reference(Box::new(Type::String))
        }
        OwnershipMode::Borrowed => Type::Reference(Box::new(bare.clone())),
        OwnershipMode::MutBorrowed => Type::MutableReference(Box::new(bare.clone())),
        OwnershipMode::Owned => return,
    };
    if sig.param_types.len() > param_idx {
        sig.param_types[param_idx] = wrapped;
    }
}

pub(super) fn bare_pass_hint_should_skip(
    programs: &[&Program],
    registry: &SignatureRegistry,
    callee_key: &str,
    param_idx: usize,
    mode: OwnershipMode,
    copy_types: &HashSet<String>,
    cache: &HardOwnedCache,
) -> bool {
    let Some(sig) = registry.get_signature(callee_key) else {
        return false;
    };
    let formal_ty = sig
        .formal_param_types
        .get(param_idx)
        .or_else(|| sig.param_types.get(param_idx));
    // `extern fn` formals are the C/FFI boundary — bare-pass must never
    // demote them to Borrowed/`&Vec`. Doing so makes wrappers that forward bare into FFI
    // look like borrow-passthrough delegates and emit `&Vec` + bare into `Vec` (E0308).
    if sig.is_extern || crate::compiler::std_stubs::runtime_owns_formals(callee_key, sig, programs)
    {
        return true;
    }
    // Path-dep / defining-module codegen already recorded owned emission for this
    // slot (`require_nonempty(value: String)` / `matches_cron(expr: CronExpr)` →
    // emit false). Importer bare-pass cannot see the defining body and must not
    // rewrite the slot to `&str` or `&mut T` (P3.619/620 → E0308 into owned formals).
    if matches!(mode, OwnershipMode::Borrowed | OwnershipMode::MutBorrowed)
        && matches!(
            sig.param_ownership.get(param_idx),
            Some(OwnershipMode::Owned)
        )
        && sig
            .emitted_rust_ref_params
            .as_ref()
            .and_then(|flags| flags.get(param_idx))
            .copied()
            == Some(false)
    {
        return true;
    }
    if matches!(mode, OwnershipMode::Borrowed)
        && callee_owned_text_builder_stores_payload(sig, param_idx)
    {
        return true;
    }
    if matches!(mode, OwnershipMode::Borrowed | OwnershipMode::MutBorrowed)
        && callee_pub_owned_formal_skip_bare_pass(
            sig, programs, registry, callee_key, param_idx, None, cache,
        )
    {
        return true;
    }
    let Some((param_name, body)) =
        find_function_body_for_registry_key(programs, callee_key, param_idx)
    else {
        return false;
    };

    match mode {
        // non-Copy Custom bare-pass targets MutBorrowed, but read-only
        // `Some(Emit { table: ast.table })` field projection must stay owned (same
        // skip as Borrowed). Asymmetric skip caused `&mut SqlAst` + E0596.
        OwnershipMode::MutBorrowed | OwnershipMode::Borrowed => {
            param_stored_in_struct_literal(body, param_name)
                || param_forwards_fields_in_call_args_only(body, param_name)
                || param_whole_binding_returned(body, param_name)
                || param_moved_into_let_binding(body, param_name)
                || param_used_only_as_match_scrutinee(body, param_name)
                || param_forwarded_bare_into_hard_owned_callee(
                    body, param_name, registry, programs, cache,
                )
                || param_has_consuming_field_or_index_move(
                    body, param_name, formal_ty, programs, copy_types,
                )
                || param_for_in_moves_element_fields(body, param_name)
        }
        OwnershipMode::Owned => false,
    }
}
