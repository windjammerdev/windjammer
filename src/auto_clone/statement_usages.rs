//! Usage collection over statements, and pattern definitions.

use super::{AutoCloneAnalysis, Usage, UsageKind};
use crate::parser::*;
use std::collections::HashMap;

impl AutoCloneAnalysis {
    /// Build a map of all variable usages in the function.
    /// Uses a global counter so that every statement across all scopes gets a unique index.
    pub(super) fn build_usage_map<'ast>(
        statements: &[&'ast Statement<'ast>],
        registry: Option<&crate::analyzer::SignatureRegistry>,
    ) -> HashMap<String, Vec<Usage>> {
        let mut map = HashMap::new();
        let mut counter: usize = 0;

        for stmt in statements.iter() {
            Self::collect_usages_from_statement(stmt, &mut counter, false, &mut map, registry);
        }

        map
    }

    /// Collect all usages of variables from a statement.
    /// `counter` is incremented for each statement to guarantee unique indices.
    pub(super) fn collect_usages_from_statement(
        stmt: &Statement,
        counter: &mut usize,
        in_loop: bool,
        map: &mut HashMap<String, Vec<Usage>>,
        registry: Option<&crate::analyzer::SignatureRegistry>,
    ) {
        let idx = *counter;
        *counter += 1;

        match stmt {
            Statement::Let { pattern, value, .. } => {
                // `let copy = param` moves the param; field reads partial-move too.
                // `let x = { match ... }` / match-as-expression: nested statements must
                // consume outer counter indices so the following body statement does not
                // collide with the Match (false `same_stmt_read_after_move` → `row.clone()`).
                if let Expression::Block { statements, .. } = value {
                    for stmt in statements {
                        Self::collect_usages_from_statement(stmt, counter, in_loop, map, registry);
                    }
                } else {
                    let value_kind = match value {
                        Expression::FieldAccess { .. } | Expression::Identifier { .. } => {
                            UsageKind::Move
                        }
                        _ => UsageKind::Read,
                    };
                    Self::collect_usages_from_expression(
                        value, idx, value_kind, in_loop, map, registry,
                    );
                }

                // Tuple / struct destructure rebinds (`let (row, id) = …`) — register all
                // pattern bindings so moves after the let refer to the new definition.
                Self::register_pattern_definitions(pattern, idx, in_loop, map);
            }
            Statement::Assignment { target, value, .. } => {
                Self::collect_usages_from_expression(
                    target,
                    idx,
                    UsageKind::Write,
                    in_loop,
                    map,
                    registry,
                );
                // Owned identifiers move on assignment; loop bodies may assign the same
                // param on every iteration (E0382 without `.clone()` at the use site).
                let value_kind = match value {
                    Expression::Identifier { .. } => UsageKind::Move,
                    _ => UsageKind::Read,
                };
                Self::collect_usages_from_expression(
                    value, idx, value_kind, in_loop, map, registry,
                );
            }
            Statement::Return {
                value: Some(expr), ..
            } => {
                Self::collect_usages_from_expression(
                    expr,
                    idx,
                    UsageKind::Move,
                    in_loop,
                    map,
                    registry,
                );
            }
            Statement::Expression { expr, .. } => {
                // A bare FieldAccess or Identifier in expression-statement position is a
                // value expression (e.g. last expression in an if/else branch). This moves
                // the value, so mark it Move so auto-clone detects loop-captured fields.
                let kind = match expr {
                    Expression::FieldAccess { .. } | Expression::Identifier { .. } => {
                        UsageKind::Move
                    }
                    _ => UsageKind::Read,
                };
                Self::collect_usages_from_expression(expr, idx, kind, in_loop, map, registry);
            }
            Statement::If {
                condition,
                then_block,
                else_block,
                ..
            } => {
                Self::collect_usages_from_expression(
                    condition,
                    idx,
                    UsageKind::Read,
                    in_loop,
                    map,
                    registry,
                );
                // a then/else that always `return`s is exclusive vs. statements
                // after the `if`. Do not treat those sibling-path uses as "later".
                let then_lens: HashMap<String, usize> =
                    map.iter().map(|(k, v)| (k.clone(), v.len())).collect();
                for stmt in then_block.iter() {
                    Self::collect_usages_from_statement(stmt, counter, in_loop, map, registry);
                }
                if Self::block_unconditionally_returns(then_block) {
                    let region_end = counter.saturating_sub(1);
                    Self::mark_diverging_early_return_usages(map, &then_lens, region_end);
                }
                if let Some(else_b) = else_block {
                    let else_lens: HashMap<String, usize> =
                        map.iter().map(|(k, v)| (k.clone(), v.len())).collect();
                    for stmt in else_b.iter() {
                        Self::collect_usages_from_statement(stmt, counter, in_loop, map, registry);
                    }
                    if Self::block_unconditionally_returns(else_b) {
                        let region_end = counter.saturating_sub(1);
                        Self::mark_diverging_early_return_usages(map, &else_lens, region_end);
                    }
                }
            }
            Statement::While {
                condition, body, ..
            } => {
                Self::collect_usages_from_expression(
                    condition,
                    idx,
                    UsageKind::Read,
                    in_loop,
                    map,
                    registry,
                );
                for stmt in body.iter() {
                    Self::collect_usages_from_statement(stmt, counter, true, map, registry);
                }
            }
            Statement::For {
                pattern,
                iterable,
                body,
                ..
            } => {
                Self::collect_usages_from_expression(
                    iterable,
                    idx,
                    UsageKind::Read,
                    in_loop,
                    map,
                    registry,
                );
                Self::register_pattern_definitions(pattern, idx, true, map);
                for stmt in body.iter() {
                    Self::collect_usages_from_statement(stmt, counter, true, map, registry);
                }
            }
            Statement::Loop { body, .. } => {
                for stmt in body.iter() {
                    Self::collect_usages_from_statement(stmt, counter, true, map, registry);
                }
            }
            Statement::Match { value, arms, .. } => {
                Self::collect_usages_from_expression(
                    value,
                    idx,
                    UsageKind::Read,
                    in_loop,
                    map,
                    registry,
                );
                for arm in arms {
                    // P3.574 / wj-cron: `Ok(expr) => { matches_cron(expr); matches_cron(expr) }`
                    // must see `expr` as a defined binding so sequential moves get `.clone()`.
                    Self::register_pattern_definitions(&arm.pattern, idx, in_loop, map);
                    // Process arm body blocks using the parent counter (like
                    // Statement::If does for then_block/else_block) so that
                    // statement indices stay synchronized with the codegen's
                    // auto_clone_counter which is global.
                    if let Expression::Block { statements, .. } = arm.body {
                        // `if let` lowers to Match. A block arm that always
                        // returns is exclusive vs. statements after the match
                        // (`return substitute(text, w)` then `return text`).
                        let lens_before: HashMap<String, usize> =
                            map.iter().map(|(k, v)| (k.clone(), v.len())).collect();
                        for stmt in statements {
                            Self::collect_usages_from_statement(
                                stmt, counter, in_loop, map, registry,
                            );
                        }
                        if Self::block_unconditionally_returns(statements) {
                            let region_end = counter.saturating_sub(1);
                            Self::mark_diverging_early_return_usages(map, &lens_before, region_end);
                        }
                    } else {
                        let lens_before: HashMap<String, usize> =
                            map.iter().map(|(k, v)| (k.clone(), v.len())).collect();
                        Self::collect_usages_from_expression(
                            arm.body,
                            idx,
                            UsageKind::Read,
                            in_loop,
                            map,
                            registry,
                        );
                        // P3.332: Ok/Err arms are exclusive — do not treat multi-arm
                        // moves of the same binding as same-stmt multi-move.
                        for (key, usages) in map.iter_mut() {
                            let start = lens_before.get(key).copied().unwrap_or(0);
                            for u in usages.iter_mut().skip(start) {
                                u.in_exclusive_match_arm = true;
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }

    fn block_unconditionally_returns(body: &[&Statement]) -> bool {
        body.last()
            .is_some_and(|s| matches!(s, Statement::Return { .. }))
    }

    fn mark_diverging_early_return_usages(
        map: &mut HashMap<String, Vec<Usage>>,
        lens_before: &HashMap<String, usize>,
        region_end: usize,
    ) {
        for (key, usages) in map.iter_mut() {
            let start = lens_before.get(key).copied().unwrap_or(0);
            for u in usages.iter_mut().skip(start) {
                // An inner `if let` that returns is a tighter exclusive region
                // than the enclosing arm that also returns
                // (`return substitute(text, w)` then `return text`).
                if u.in_diverging_early_return {
                    u.diverging_region_end = u.diverging_region_end.min(region_end);
                } else {
                    u.in_diverging_early_return = true;
                    u.diverging_region_end = region_end;
                }
            }
        }
    }

    /// Register pattern bindings as definitions (for for-loop variables, match bindings, etc.)
    fn register_pattern_definitions(
        pattern: &crate::parser::Pattern,
        statement_idx: usize,
        in_loop: bool,
        map: &mut HashMap<String, Vec<Usage>>,
    ) {
        match pattern {
            crate::parser::Pattern::Identifier(name)
            | crate::parser::Pattern::MutBinding(name)
            | crate::parser::Pattern::Ref(name)
            | crate::parser::Pattern::RefMut(name) => {
                map.entry(name.clone()).or_default().push(Usage {
                    statement_idx,
                    kind: UsageKind::Definition,
                    is_move: false,
                    in_loop,
                    is_projection_parent: false,
                    in_exclusive_match_arm: false,
                    in_diverging_early_return: false,
                    diverging_region_end: 0,
                });
            }
            crate::parser::Pattern::Tuple(patterns) => {
                for p in patterns {
                    Self::register_pattern_definitions(p, statement_idx, in_loop, map);
                }
            }
            crate::parser::Pattern::Or(patterns) => {
                for p in patterns {
                    Self::register_pattern_definitions(p, statement_idx, in_loop, map);
                }
            }
            crate::parser::Pattern::Reference(inner) => {
                Self::register_pattern_definitions(inner, statement_idx, in_loop, map);
            }
            crate::parser::Pattern::EnumVariant(_, binding) => match binding {
                crate::parser::EnumPatternBinding::Single(name) => {
                    map.entry(name.clone()).or_default().push(Usage {
                        statement_idx,
                        kind: UsageKind::Definition,
                        is_move: false,
                        in_loop,
                        is_projection_parent: false,
                        in_exclusive_match_arm: false,
                        in_diverging_early_return: false,
                        diverging_region_end: 0,
                    });
                }
                crate::parser::EnumPatternBinding::Tuple(patterns) => {
                    for p in patterns {
                        Self::register_pattern_definitions(p, statement_idx, in_loop, map);
                    }
                }
                crate::parser::EnumPatternBinding::Struct(fields, _) => {
                    for (_, p) in fields {
                        Self::register_pattern_definitions(p, statement_idx, in_loop, map);
                    }
                }
                crate::parser::EnumPatternBinding::None
                | crate::parser::EnumPatternBinding::Wildcard => {}
            },
            crate::parser::Pattern::Wildcard
            | crate::parser::Pattern::Literal(_)
            | crate::parser::Pattern::Range { .. } => {}
        }
    }
}
