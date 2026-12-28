// Automatic clone insertion for Windjammer ergonomics
//
// Philosophy: Users should NEVER need to write .clone() manually.
// The compiler should automatically insert clones when:
// 1. A value is moved AND used again later
// 2. A value is passed to a function that takes ownership AND used again
// 3. A value is stored in a collection AND used again
//
// This module tracks variable usage and determines where clones are needed.

use crate::parser::*;
use std::collections::HashMap;

mod binding_reuse;
mod call_arg_usage_kinds;
mod expression_usages;
mod self_field_moves;
mod statement_usages;
mod string_literal_vars;
mod variable_usage_analysis;
mod writeback;

/// Tracks where automatic clones should be inserted
#[derive(Debug, Clone, Default)]
pub struct AutoCloneAnalysis {
    /// Variables that need to be cloned at specific usage sites
    /// Key: (variable_name, statement_index)
    /// Value: reason for clone
    pub clone_sites: HashMap<(String, usize), CloneReason>,
    /// Variables that are bound to string literals (don't need .clone())
    /// These are Copy types (references) so .clone() is a no-op
    pub string_literal_vars: std::collections::HashSet<String>,
    /// Names bound inside the analyzed function (parameters and `let`/pattern definitions).
    /// Any other bare identifier is a module-level item (const/static/fn) rather than a
    /// local, which the usage analysis cannot see the definition of.
    pub bound_names: std::collections::HashSet<String>,
    /// MOVE-LAST-USE: bindings whose last use (`ir::liveness::dying_in`) is in the statement being
    /// emitted (set per statement by the Rust backend); no reuse clone is ever needed there.
    pub dying_here: std::collections::HashSet<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum CloneReason {
    /// Value is moved here but used again later
    MovedButUsedLater,
}

impl AutoCloneAnalysis {
    pub fn new() -> Self {
        Self::default()
    }

    /// Drop clone sites recorded for module-level items mistaken for locals. A `const` is
    /// re-instantiated at every use and never moves, so a "moved then used again" clone is
    /// meaningless (and for a `&'static str` const `.clone()` would leave the value a `&str`).
    /// `is_module_item` is answered by the caller, which owns the module/library symbol table.
    pub fn forget_module_item_clone_sites(&mut self, is_module_item: impl Fn(&str) -> bool) {
        let bound = &self.bound_names;
        self.clone_sites
            .retain(|(name, _), _| bound.contains(name) || !is_module_item(name));
    }

    /// Analyze a function to determine where clones should be inserted
    pub fn analyze_function(func: &FunctionDecl) -> Self {
        Self::analyze_function_with_registry(func, None)
    }

    /// Like [`analyze_function`], but treats args to field-extract callees as borrows not moves.
    pub fn analyze_function_with_registry(
        func: &FunctionDecl,
        registry: Option<&crate::analyzer::SignatureRegistry>,
    ) -> Self {
        let mut analysis = AutoCloneAnalysis::new();

        // Track variables bound to string literals (don't need .clone())
        analysis.find_string_literal_vars(&func.body);

        // Track all variable usages
        let mut usage_map = Self::build_usage_map(&func.body, registry);

        // Register function parameters as definitions at statement_idx 0.
        // Without this, parameters are skipped by analyze_variable_usages
        // because they have no Definition usage, causing auto-clone to miss
        // parameters used multiple times (E0382).
        for param in &func.parameters {
            if param.name == "self" {
                continue;
            }
            let usages = usage_map.entry(param.name.clone()).or_default();
            let has_def = usages.iter().any(|u| u.kind == UsageKind::Definition);
            if !has_def {
                usages.insert(
                    0,
                    Usage {
                        kind: UsageKind::Definition,
                        statement_idx: 0,
                        is_move: false,
                        in_loop: false,
                        is_projection_parent: false,
                        in_exclusive_match_arm: false,
                        in_diverging_early_return: false,
                        diverging_region_end: 0,
                    },
                );
            }
        }

        analysis.bound_names = usage_map
            .iter()
            .filter(|(_, usages)| usages.iter().any(|u| u.kind == UsageKind::Definition))
            .map(|(name, _)| name.clone())
            .collect();

        // For each variable, determine if it needs clones
        for (var_name, usages) in &usage_map {
            analysis.analyze_variable_usages(var_name, usages, &func.body);
        }

        // Partial-move detection: if a field path like "s.item" is moved,
        // and the root variable "s" has later uses, the field access must
        // be cloned to avoid a partial move error (E0382).
        analysis.detect_partial_moves(&usage_map, &func.body);
        Self::detect_match_scrutinee_reuse(&func.body, &mut analysis);

        analysis
    }

    fn callee_arg_field_extracts(
        function: &Expression,
        arg_index: usize,
        registry: &crate::analyzer::SignatureRegistry,
    ) -> bool {
        let Some(callee_name) = Self::callee_name_from_call_function(function) else {
            return false;
        };
        let simple = callee_name.rsplit("::").next().unwrap_or(&callee_name);
        let Some(sig) = registry
            .get_signature(&callee_name)
            .or_else(|| registry.lookup_method(&callee_name))
            .or_else(|| registry.find_signature_ending_with(simple))
        else {
            return false;
        };
        let param_idx = sig.arg_param_index(arg_index);
        Self::sig_arg_is_field_extract_shared_borrow(sig, param_idx)
    }

    /// Method-call argument usage: prefer Move unless every matching signature agrees
    /// the formal is a shared borrow. Homonyms like `HashMap::get` (borrowed key) and
    /// `StorageEngine::get` (owned `Txn`) must not let the map-key name win — missing
    /// `.clone()` on owned reuse is E0382.
    fn method_call_arg_usage_kind(
        method: &str,
        arg_index: usize,
        arg_count: usize,
        registry: Option<&crate::analyzer::SignatureRegistry>,
    ) -> UsageKind {
        let Some(registry) = registry else {
            return UsageKind::Move;
        };

        let mut saw_candidate = false;
        let mut any_owned_move = false;
        let mut all_shared_borrow = true;

        for (_key, sig) in registry.signatures_for_method_name(method) {
            let user_args = if sig.has_self_receiver {
                sig.param_ownership.len().saturating_sub(1)
            } else {
                sig.param_ownership.len()
            };
            if user_args != arg_count {
                continue;
            }
            saw_candidate = true;
            let pidx = sig.arg_param_index(arg_index);
            if Self::sig_arg_is_shared_borrow_formal(sig, pidx) {
                continue;
            }
            // Bare owned WJ formals on *user* methods (`clips: Vec<Clip>`) must Move
            // even when analyzer Borrowed + `runtime_wj_owned_rust_borrowed` would
            // auto-borrow (P3.647). Runtime-std callees (`json::is_array`) still use
            // the borrow baseline so multipass records Read not `&v.clone()` (P3.668).
            let bare_owned_ast = sig
                .formal_param_type(pidx)
                .or_else(|| sig.formal_param_types.get(pidx))
                .is_some_and(|t| {
                    !matches!(
                        t,
                        crate::parser::Type::Reference(_)
                            | crate::parser::Type::MutableReference(_)
                    )
                });
            let runtime_std_callee = Self::callee_is_runtime_std_baseline(&sig.name);
            if !(bare_owned_ast && !runtime_std_callee)
                && crate::codegen::rust::stdlib_method_traits::runtime_std_param_needs_auto_borrow_resolved(
                    registry,
                    &sig.name,
                    Some(sig),
                    arg_index,
                )
            {
                continue;
            }
            any_owned_move = true;
            all_shared_borrow = false;
        }

        if any_owned_move {
            return UsageKind::Move;
        }
        if saw_candidate && all_shared_borrow {
            return UsageKind::Read;
        }
        // No conclusive signature — default Move (safe for owned Custom reuse).
        UsageKind::Move
    }

    fn free_call_arg_usage_kind_by_name(
        callee_name: &str,
        arg_index: usize,
        arg_count: usize,
        registry: &crate::analyzer::SignatureRegistry,
    ) -> UsageKind {
        let simple = callee_name.rsplit("::").next().unwrap_or(callee_name);
        let Some(sig) = registry
            .get_signature(callee_name)
            .or_else(|| registry.lookup_method(callee_name))
            .or_else(|| registry.find_signature_ending_with(simple))
        else {
            return UsageKind::Move;
        };
        let user_args = if sig.has_self_receiver {
            sig.param_ownership.len().saturating_sub(1)
        } else {
            sig.param_ownership.len()
        };
        if arg_count > 0 && user_args != arg_count {
            return UsageKind::Move;
        }
        let pidx = sig.arg_param_index(arg_index);
        if Self::sig_arg_is_shared_borrow_formal(sig, pidx) {
            return UsageKind::Read;
        }
        // Same P3.647 / P3.668 policy as method_call_arg_usage_kind.
        // `self.evaluate_node(...)` is often Call(FieldAccess(self, …)) here.
        let bare_owned_ast = sig
            .formal_param_type(pidx)
            .or_else(|| sig.formal_param_types.get(pidx))
            .is_some_and(|t| {
                !matches!(
                    t,
                    crate::parser::Type::Reference(_) | crate::parser::Type::MutableReference(_)
                )
            });
        let runtime_std_callee = Self::callee_is_runtime_std_baseline(callee_name)
            || Self::callee_is_runtime_std_baseline(&sig.name);
        if !(bare_owned_ast && !runtime_std_callee)
            && crate::codegen::rust::stdlib_method_traits::runtime_std_param_needs_auto_borrow_resolved(
                registry,
                callee_name,
                Some(sig),
                arg_index,
            )
        {
            UsageKind::Read
        } else {
            UsageKind::Move
        }
    }

    fn callee_is_runtime_std_baseline(callee_name: &str) -> bool {
        if crate::codegen::rust::stdlib_method_traits::callee_path_is_runtime_std(callee_name) {
            return true;
        }
        let stdlib = crate::analyzer::SignatureRegistry::stdlib();
        stdlib.get_signature(callee_name).is_some()
            || stdlib.get_fallback_signature(callee_name).is_some()
    }

    /// `vec![a, b]` moves its elements into the new collection, whatever the consumer of the
    /// collection does; `format!` / `println!` and friends only read their arguments.
    fn collect_macro_arg_usages(
        name: &str,
        args: &[&Expression],
        idx: usize,
        in_loop: bool,
        map: &mut HashMap<String, Vec<Usage>>,
        registry: Option<&crate::analyzer::SignatureRegistry>,
    ) {
        let kind = if name == "vec" {
            UsageKind::Move
        } else {
            UsageKind::Read
        };
        for arg in args {
            Self::collect_usages_from_expression(arg, idx, kind, in_loop, map, registry);
        }
    }

    /// Detect partial moves: field accesses like `s.item` where `s` is used later.
    /// When `s.item` is moved (e.g., passed to a function taking ownership) and `s`
    /// itself is used afterwards, `s.item` must be cloned to avoid E0382.
    fn detect_partial_moves(
        &mut self,
        usage_map: &HashMap<String, Vec<Usage>>,
        statements: &[&Statement],
    ) {
        let field_paths: Vec<String> = usage_map
            .keys()
            .filter(|k| k.contains('.') && !k.contains('('))
            .cloned()
            .collect();

        for path in &field_paths {
            let Some(dot_pos) = path.find('.') else {
                continue;
            };
            let root = &path[..dot_pos];

            let Some(root_usages) = usage_map.get(root) else {
                continue;
            };

            let Some(field_usages) = usage_map.get(path.as_str()) else {
                continue;
            };

            let field_moves: Vec<&Usage> = field_usages
                .iter()
                .filter(|u| u.is_move && u.kind != UsageKind::Definition)
                .collect();

            for field_move in &field_moves {
                // The root or an intermediate path (`request.obj` after `request.obj.kind` moved) used whole
                // later; projection-parent Reads (`buf` in `buf.next`) are not: distinct fields may move.
                let prefixes = path
                    .match_indices('.')
                    .skip(1)
                    .filter_map(|(pos, _)| usage_map.get(&path[..pos]));
                let root_used_later =
                    std::iter::once(root_usages)
                        .chain(prefixes)
                        .flatten()
                        .any(|u| {
                            u.kind != UsageKind::Definition
                                && !u.is_projection_parent
                                && u.statement_idx > field_move.statement_idx
                        });
                let field_used_later = field_usages.iter().any(|u| {
                    u.kind != UsageKind::Definition && u.statement_idx > field_move.statement_idx
                });

                // Moving a non-Copy field off `&self` is always a move-out of a shared
                // reference (E0507) — clone even when `self` is not used again later.
                // Example: `let lo = self.start.bytes; let hi = self.end.bytes` must
                // clone both, not only the first field when `self` is reused.
                // Exception: writeback patterns (codegen emits `mem::take` / bare move):
                // - extract-assign: `let mut x = self.f; …; self.f = x` (regression-042)
                // - call-arg writeback: `let r = f(self.f); …; self.f = r.remaining`
                // Exception: owned-self wither (`let mut items = self.items` then
                // reconstruct `Builder { graph: self.graph, … }`, or struct-lit-only
                // `PassBuilder { graph: self.graph, … }`) — analyzer 2.5 keeps `self`
                // Owned; distinct fields may move.
                if root == "self"
                    && Self::self_field_has_writeback(statements, path, field_move.statement_idx)
                {
                    continue;
                }
                // Only force-clone every `self.field` when there is no owned-self field
                // move in the body. Struct-lit withers count as moves (product
                // `PassBuilder::shader`) — previously only `let x = self.field` did.
                let self_always_clone =
                    root == "self" && !Self::stmts_contain_owned_self_field_move(statements);
                if self_always_clone || root_used_later || field_used_later {
                    self.clone_sites.insert(
                        (path.clone(), field_move.statement_idx),
                        CloneReason::MovedButUsedLater,
                    );
                }
            }
        }
    }

    fn expr_is_self_field_move(expr: &Expression) -> bool {
        matches!(
            expr,
            Expression::FieldAccess { object, .. }
                if matches!(&**object, Expression::Identifier { name, .. } if name == "self")
        )
    }

    /// Check if a variable needs to be cloned at a specific statement
    pub fn needs_clone(&self, var_name: &str, statement_idx: usize) -> Option<&CloneReason> {
        // Don't clone string literal variables (they're just &str references)
        if self.string_literal_vars.contains(var_name) || self.dying_here.contains(var_name) {
            return None;
        }
        self.clone_sites.get(&(var_name.to_string(), statement_idx))
    }

    /// True when analysis recorded any clone site for this binding (used when nested
    /// statement indices in codegen don't match flat auto_clone indices).
    pub fn needs_clone_anywhere(&self, var_name: &str) -> bool {
        if self.string_literal_vars.contains(var_name) || self.dying_here.contains(var_name) {
            return false;
        }
        self.clone_sites.keys().any(|(n, _)| n == var_name)
    }
}

#[derive(Debug, Clone, PartialEq)]
struct Usage {
    statement_idx: usize,
    kind: UsageKind,
    is_move: bool,
    in_loop: bool,
    /// True when this use exists only because a field/index chain projected through
    /// the binding (`buf` in `buf.scores`). Distinct field moves must not treat these
    // as whole-root reuse.
    is_projection_parent: bool,
    /// True when this use is in a Match arm expression body (arms are exclusive).
    /// Multiple moves of the same binding across Ok/Err arms must not force `.clone()`
    /// (P3.332 `recv` returning `rx` from each arm).
    in_exclusive_match_arm: bool,
    /// True when this use is in an `if` then/else that unconditionally `return`s
    /// Later sibling-path uses after the `if` are not reachable.
    in_diverging_early_return: bool,
    /// Last statement index belonging to that diverging block (inclusive).
    diverging_region_end: usize,
}

impl Usage {
    /// Later-statement reuse on a complementary path after a diverging `return`
    // is not reachable. Same-block uses still conflict.
    fn has_reachable_later_use(&self, other: &Usage) -> bool {
        if other.statement_idx <= self.statement_idx {
            return false;
        }
        if self.in_diverging_early_return {
            other.statement_idx <= self.diverging_region_end
        } else {
            true
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum UsageKind {
    Definition,
    Read,
    Write,
    Move,
}

#[cfg(test)]
#[path = "auto_clone_tests.rs"]
mod tests;
