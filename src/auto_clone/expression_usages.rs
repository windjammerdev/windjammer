//! Usage collection over expressions.

use super::{AutoCloneAnalysis, Usage, UsageKind};
use crate::parser::*;
use std::collections::HashMap;

impl AutoCloneAnalysis {
    /// Extract a path string from an expression (e.g., "config.paths", "obj.method()", "items[0]")
    fn extract_expression_path(expr: &Expression) -> Option<String> {
        match expr {
            Expression::Identifier { name, .. } => Some(name.clone()),
            Expression::FieldAccess { object, field, .. } => {
                // Recursively build the path: object.field
                Self::extract_expression_path(object)
                    .map(|base_path| format!("{}.{}", base_path, field))
            }
            Expression::MethodCall { object, method, .. } => {
                // Build path for method calls: object.method()
                Self::extract_expression_path(object)
                    .map(|base_path| format!("{}.{}()", base_path, method))
            }
            Expression::Index { object, index, .. } => {
                // Build path for index expressions: object[index]
                // For simplicity, we use [*] as a placeholder since the actual index
                // might vary (e.g., items[0], items[i])
                if let Some(base_path) = Self::extract_expression_path(object) {
                    // Try to get a more specific index if it's a literal
                    let index_str = match index {
                        Expression::Literal {
                            value: crate::parser::Literal::Int(n),
                            ..
                        } => n.to_string(),
                        Expression::Identifier { name, .. } => name.clone(),
                        _ => "*".to_string(), // Generic placeholder
                    };
                    Some(format!("{}[{}]", base_path, index_str))
                } else {
                    None
                }
            }
            _ => None,
        }
    }

    /// Record that `expr` is only touched as the parent of a field projection
    /// (`buf` inside `buf.scores`). Nested chains mark each identifier root once.
    fn collect_field_projection_parent_usages(
        expr: &Expression,
        idx: usize,
        in_loop: bool,
        map: &mut HashMap<String, Vec<Usage>>,
        registry: Option<&crate::analyzer::SignatureRegistry>,
    ) {
        match expr {
            Expression::Identifier { name, .. } => {
                map.entry(name.clone()).or_default().push(Usage {
                    statement_idx: idx,
                    kind: UsageKind::Read,
                    is_move: false,
                    in_loop,
                    is_projection_parent: true,
                    in_exclusive_match_arm: false,
                    in_diverging_early_return: false,
                    diverging_region_end: 0,
                });
            }
            Expression::FieldAccess { object, .. } => {
                if let Some(path) = Self::extract_expression_path(expr) {
                    map.entry(path).or_default().push(Usage {
                        statement_idx: idx,
                        kind: UsageKind::Read,
                        is_move: false,
                        in_loop,
                        is_projection_parent: true,
                        in_exclusive_match_arm: false,
                        in_diverging_early_return: false,
                        diverging_region_end: 0,
                    });
                }
                Self::collect_field_projection_parent_usages(object, idx, in_loop, map, registry);
            }
            _ => {
                Self::collect_usages_from_expression(
                    expr,
                    idx,
                    UsageKind::Read,
                    in_loop,
                    map,
                    registry,
                );
            }
        }
    }

    /// Collect usages from an expression
    pub(super) fn collect_usages_from_expression(
        expr: &Expression,
        idx: usize,
        kind: UsageKind,
        in_loop: bool,
        map: &mut HashMap<String, Vec<Usage>>,
        registry: Option<&crate::analyzer::SignatureRegistry>,
    ) {
        match expr {
            Expression::Identifier { name, .. } => {
                map.entry(name.clone()).or_default().push(Usage {
                    statement_idx: idx,
                    kind,
                    is_move: kind == UsageKind::Move,
                    in_loop,
                    is_projection_parent: false,
                    in_exclusive_match_arm: false,
                    in_diverging_early_return: false,
                    diverging_region_end: 0,
                });
            }
            Expression::FieldAccess { object, .. } => {
                if let Some(path) = Self::extract_expression_path(expr) {
                    map.entry(path).or_default().push(Usage {
                        statement_idx: idx,
                        kind,
                        is_move: kind == UsageKind::Move,
                        in_loop,
                        is_projection_parent: false,
                        in_exclusive_match_arm: false,
                        in_diverging_early_return: false,
                        diverging_region_end: 0,
                    });
                }
                // Parent binding uses from `root.field` are not whole-root reuse.
                Self::collect_field_projection_parent_usages(object, idx, in_loop, map, registry);
            }
            Expression::Call {
                function,
                arguments,
                ..
            } => {
                // Parser often emits `Call(FieldAccess)` for `recv.method(args)` —
                // treat like MethodCall so `&self` receivers stay Reads (not moves via
                // FieldAccess path bookkeeping alone).
                if let Expression::FieldAccess {
                    object,
                    field: method,
                    ..
                } = function
                {
                    if let Some(path) = Self::extract_expression_path(expr) {
                        map.entry(path).or_default().push(Usage {
                            statement_idx: idx,
                            kind,
                            is_move: kind == UsageKind::Move,
                            in_loop,
                            is_projection_parent: false,
                            in_exclusive_match_arm: false,
                            in_diverging_early_return: false,
                            diverging_region_end: 0,
                        });
                    }
                    Self::collect_usages_from_expression(
                        object,
                        idx,
                        UsageKind::Read,
                        in_loop,
                        map,
                        registry,
                    );
                    for (i, (_label, arg_expr)) in arguments.iter().enumerate() {
                        // Prefer `json::is_array` over bare method-name homonyms so
                        // runtime-std `&Value` wins over WJ owned stubs (json multipass).
                        let arg_kind =
                            if let (Some(registry), Expression::Identifier { name: module, .. }) =
                                (registry, &**object)
                            {
                                let qualified = format!("{module}::{method}");
                                Self::free_call_arg_usage_kind_by_name(
                                    &qualified,
                                    i,
                                    arguments.len(),
                                    registry,
                                )
                            } else {
                                Self::method_call_arg_usage_kind(
                                    method,
                                    i,
                                    arguments.len(),
                                    registry,
                                )
                            };
                        Self::collect_usages_from_expression(
                            arg_expr, idx, arg_kind, in_loop, map, registry,
                        );
                    }
                } else {
                    Self::collect_usages_from_expression(
                        function,
                        idx,
                        UsageKind::Read,
                        in_loop,
                        map,
                        registry,
                    );
                    for (i, (_label, arg_expr)) in arguments.iter().enumerate() {
                        let arg_kind = if registry
                            .is_some_and(|r| Self::callee_arg_field_extracts(function, i, r))
                        {
                            UsageKind::Read
                        } else {
                            Self::free_call_arg_usage_kind(function, i, arguments.len(), registry)
                        };
                        Self::collect_usages_from_expression(
                            arg_expr, idx, arg_kind, in_loop, map, registry,
                        );
                    }
                }
            }
            Expression::MethodCall {
                object,
                method,
                arguments,
                ..
            } => {
                // Explicit `.clone()` masks bare binding moves in reuse analysis;
                // still register a move so preserve_for_reuse / auto-clone fire.
                if crate::type_classification::is_language_level_explicit_clone(method)
                    && arguments.is_empty()
                    && matches!(&**object, Expression::Identifier { .. })
                {
                    Self::collect_usages_from_expression(
                        object,
                        idx,
                        UsageKind::Move,
                        in_loop,
                        map,
                        registry,
                    );
                    return;
                }
                if let Some(path) = Self::extract_expression_path(expr) {
                    map.entry(path).or_default().push(Usage {
                        statement_idx: idx,
                        kind,
                        is_move: kind == UsageKind::Move,
                        in_loop,
                        is_projection_parent: false,
                        in_exclusive_match_arm: false,
                        in_diverging_early_return: false,
                        diverging_region_end: 0,
                    });
                }
                Self::collect_usages_from_expression(
                    object,
                    idx,
                    UsageKind::Read,
                    in_loop,
                    map,
                    registry,
                );
                for (i, (_label, arg_expr)) in arguments.iter().enumerate() {
                    // Signature-driven: owned formals move (need `.clone()` on reuse).
                    // Module-qualified `json.is_array(v)` must use `json::is_array` so
                    // runtime-std `&Value` beats WJ owned stubs (multipass clone bug).
                    let arg_kind =
                        if let (Some(registry), Expression::Identifier { name: module, .. }) =
                            (registry, &**object)
                        {
                            let qualified = format!("{module}::{method}");
                            Self::free_call_arg_usage_kind_by_name(
                                &qualified,
                                i,
                                arguments.len(),
                                registry,
                            )
                        } else {
                            Self::method_call_arg_usage_kind(method, i, arguments.len(), registry)
                        };
                    Self::collect_usages_from_expression(
                        arg_expr, idx, arg_kind, in_loop, map, registry,
                    );
                }
            }
            Expression::Binary { left, right, .. } => {
                Self::collect_usages_from_expression(
                    left,
                    idx,
                    UsageKind::Read,
                    in_loop,
                    map,
                    registry,
                );
                Self::collect_usages_from_expression(
                    right,
                    idx,
                    UsageKind::Read,
                    in_loop,
                    map,
                    registry,
                );
            }
            Expression::Unary { operand, .. } => {
                Self::collect_usages_from_expression(
                    operand,
                    idx,
                    UsageKind::Read,
                    in_loop,
                    map,
                    registry,
                );
            }
            Expression::Index { object, index, .. } => {
                if let Some(path) = Self::extract_expression_path(expr) {
                    map.entry(path).or_default().push(Usage {
                        statement_idx: idx,
                        kind,
                        is_move: kind == UsageKind::Move,
                        in_loop,
                        is_projection_parent: false,
                        in_exclusive_match_arm: false,
                        in_diverging_early_return: false,
                        diverging_region_end: 0,
                    });
                }
                Self::collect_usages_from_expression(
                    object,
                    idx,
                    UsageKind::Read,
                    in_loop,
                    map,
                    registry,
                );
                Self::collect_usages_from_expression(
                    index,
                    idx,
                    UsageKind::Read,
                    in_loop,
                    map,
                    registry,
                );
            }
            Expression::Tuple { elements, .. } => {
                for elem in elements {
                    let elem_kind = match elem {
                        Expression::Identifier { .. } | Expression::FieldAccess { .. } => {
                            UsageKind::Move
                        }
                        _ => UsageKind::Read,
                    };
                    Self::collect_usages_from_expression(
                        elem, idx, elem_kind, in_loop, map, registry,
                    );
                }
            }
            Expression::Array { elements, .. } => {
                for elem in elements {
                    Self::collect_usages_from_expression(
                        elem,
                        idx,
                        UsageKind::Move,
                        in_loop,
                        map,
                        registry,
                    );
                }
            }
            Expression::StructLiteral { fields, .. } => {
                for (_, field_expr) in fields {
                    Self::collect_usages_from_expression(
                        field_expr,
                        idx,
                        UsageKind::Move,
                        in_loop,
                        map,
                        registry,
                    );
                }
            }
            Expression::Block { statements, .. } => {
                let mut block_counter = idx + 1;
                for stmt in statements {
                    Self::collect_usages_from_statement(
                        stmt,
                        &mut block_counter,
                        in_loop,
                        map,
                        registry,
                    );
                }
            }
            Expression::Cast { expr, .. } => {
                Self::collect_usages_from_expression(
                    expr,
                    idx,
                    UsageKind::Read,
                    in_loop,
                    map,
                    registry,
                );
            }
            Expression::Range { start, end, .. } => {
                Self::collect_usages_from_expression(
                    start,
                    idx,
                    UsageKind::Read,
                    in_loop,
                    map,
                    registry,
                );
                Self::collect_usages_from_expression(
                    end,
                    idx,
                    UsageKind::Read,
                    in_loop,
                    map,
                    registry,
                );
            }
            Expression::TryOp { expr, .. } => {
                Self::collect_usages_from_expression(
                    expr,
                    idx,
                    UsageKind::Read,
                    in_loop,
                    map,
                    registry,
                );
            }
            Expression::Await { expr, .. } => {
                Self::collect_usages_from_expression(
                    expr,
                    idx,
                    UsageKind::Read,
                    in_loop,
                    map,
                    registry,
                );
            }
            Expression::Scope { body, .. } => {
                Self::collect_usages_from_expression(
                    body,
                    idx,
                    UsageKind::Read,
                    in_loop,
                    map,
                    registry,
                );
            }
            Expression::Select { arms, .. } => {
                for a in arms {
                    for e in a.source.into_iter().chain(std::iter::once(a.body)) {
                        Self::collect_usages_from_expression(
                            e,
                            idx,
                            UsageKind::Read,
                            in_loop,
                            map,
                            registry,
                        );
                    }
                }
            }
            Expression::MacroInvocation { name, args, .. } => {
                Self::collect_macro_arg_usages(name, args, idx, in_loop, map, registry)
            }
            Expression::MapLiteral { pairs, .. } => {
                for (key, value) in pairs {
                    Self::collect_usages_from_expression(
                        key,
                        idx,
                        UsageKind::Move,
                        in_loop,
                        map,
                        registry,
                    );
                    Self::collect_usages_from_expression(
                        value,
                        idx,
                        UsageKind::Move,
                        in_loop,
                        map,
                        registry,
                    );
                }
            }
            _ => {}
        }
    }
}
