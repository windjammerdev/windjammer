//! Whether a binding is used again, including match scrutinee reuse.

use super::{AutoCloneAnalysis, CloneReason};
use crate::parser::*;

impl AutoCloneAnalysis {
    fn match_arm_reuses_binding(arm_body: &Expression, name: &str) -> bool {
        match arm_body {
            Expression::Block { statements, .. } => statements
                .iter()
                .any(|s| Self::statement_uses_binding(s, name)),
            other => Self::expression_uses_binding(other, name),
        }
    }

    fn statement_uses_binding(stmt: &Statement, name: &str) -> bool {
        match stmt {
            Statement::Return { value: Some(e), .. }
            | Statement::Expression { expr: e, .. }
            | Statement::Const { value: e, .. }
            | Statement::Static { value: e, .. } => Self::expression_uses_binding(e, name),
            Statement::Let {
                value, else_block, ..
            } => {
                Self::expression_uses_binding(value, name)
                    || else_block.as_ref().is_some_and(|stmts| {
                        stmts.iter().any(|s| Self::statement_uses_binding(s, name))
                    })
            }
            Statement::Assignment { target, value, .. } => {
                Self::expression_uses_binding(target, name)
                    || Self::expression_uses_binding(value, name)
            }
            Statement::If {
                condition,
                then_block,
                else_block,
                ..
            } => {
                Self::expression_uses_binding(condition, name)
                    || then_block
                        .iter()
                        .any(|s| Self::statement_uses_binding(s, name))
                    || else_block.as_ref().is_some_and(|stmts| {
                        stmts.iter().any(|s| Self::statement_uses_binding(s, name))
                    })
            }
            // P3.642: nested match in Ok arm reuses scrutinee call args
            // (`match decode_store(snapshot)` under `match todos_to_json`).
            Statement::Match { value, arms, .. } => {
                Self::expression_uses_binding(value, name)
                    || arms.iter().any(|arm| {
                        arm.guard
                            .is_some_and(|g| Self::expression_uses_binding(g, name))
                            || Self::match_arm_reuses_binding(arm.body, name)
                    })
            }
            Statement::For { iterable, body, .. }
            | Statement::While {
                condition: iterable,
                body,
                ..
            } => {
                Self::expression_uses_binding(iterable, name)
                    || body.iter().any(|s| Self::statement_uses_binding(s, name))
            }
            Statement::Loop { body, .. } => {
                body.iter().any(|s| Self::statement_uses_binding(s, name))
            }
            Statement::Defer { statement, .. } => Self::statement_uses_binding(statement, name),
            _ => false,
        }
    }

    fn expression_uses_binding(expr: &Expression, name: &str) -> bool {
        match expr {
            Expression::Identifier { name: id, .. } => id == name,
            Expression::Block { statements, .. } => statements
                .iter()
                .any(|s| Self::statement_uses_binding(s, name)),
            Expression::Call {
                function,
                arguments,
                ..
            } => {
                Self::expression_uses_binding(function, name)
                    || arguments
                        .iter()
                        .any(|(_, a)| Self::expression_uses_binding(a, name))
            }
            Expression::MethodCall {
                object, arguments, ..
            } => {
                Self::expression_uses_binding(object, name)
                    || arguments
                        .iter()
                        .any(|(_, a)| Self::expression_uses_binding(a, name))
            }
            Expression::Tuple { elements, .. } | Expression::Array { elements, .. } => elements
                .iter()
                .any(|e| Self::expression_uses_binding(e, name)),
            Expression::Binary { left, right, .. }
            | Expression::Range {
                start: left,
                end: right,
                ..
            } => {
                Self::expression_uses_binding(left, name)
                    || Self::expression_uses_binding(right, name)
            }
            Expression::Unary { operand, .. } => Self::expression_uses_binding(operand, name),
            Expression::FieldAccess { object, .. } => Self::expression_uses_binding(object, name),
            Expression::Index { object, index, .. } => {
                Self::expression_uses_binding(object, name)
                    || Self::expression_uses_binding(index, name)
            }
            Expression::StructLiteral { fields, .. } => fields
                .iter()
                .any(|(_, e)| Self::expression_uses_binding(e, name)),
            Expression::MapLiteral { pairs, .. } => pairs.iter().any(|(k, v)| {
                Self::expression_uses_binding(k, name) || Self::expression_uses_binding(v, name)
            }),
            Expression::Closure { body, .. } => Self::expression_uses_binding(body, name),
            Expression::Cast { expr, .. }
            | Expression::TryOp { expr, .. }
            | Expression::Await { expr, .. }
            | Expression::AsyncCall { expr, .. }
            | Expression::SpawnCall { expr, .. }
            | Expression::Scope { body: expr, .. } => Self::expression_uses_binding(expr, name),
            Expression::Select { arms, .. } => arms.iter().any(|a| {
                a.source
                    .is_some_and(|s| Self::expression_uses_binding(s, name))
                    || Self::expression_uses_binding(a.body, name)
            }),
            Expression::MacroInvocation { args, .. } => {
                args.iter().any(|e| Self::expression_uses_binding(e, name))
            }
            Expression::Literal { .. } => false,
        }
    }

    pub(super) fn detect_match_scrutinee_reuse(
        statements: &[&Statement],
        analysis: &mut AutoCloneAnalysis,
    ) {
        let mut counter: usize = 0;
        for stmt in statements {
            Self::detect_match_scrutinee_reuse_stmt(stmt, &mut counter, analysis);
        }
    }

    /// P3.642: also walk Matches nested under `If` / arm blocks (todo-cli export/stats).
    fn detect_match_scrutinee_reuse_stmt(
        stmt: &Statement,
        counter: &mut usize,
        analysis: &mut AutoCloneAnalysis,
    ) {
        let idx = *counter;
        *counter += 1;
        if let Statement::Match { value, arms, .. } = stmt {
            Self::record_match_scrutinee_arg_clones(value, arms, idx, analysis);
            for arm in arms {
                if let Expression::Block { statements, .. } = arm.body {
                    for s in statements {
                        Self::detect_match_scrutinee_reuse_stmt(s, counter, analysis);
                    }
                }
            }
            return;
        }
        match stmt {
            Statement::If {
                then_block,
                else_block,
                ..
            } => {
                for s in then_block {
                    Self::detect_match_scrutinee_reuse_stmt(s, counter, analysis);
                }
                if let Some(e) = else_block {
                    for s in e {
                        Self::detect_match_scrutinee_reuse_stmt(s, counter, analysis);
                    }
                }
            }
            Statement::While { body, .. }
            | Statement::For { body, .. }
            | Statement::Loop { body, .. } => {
                for s in body {
                    Self::detect_match_scrutinee_reuse_stmt(s, counter, analysis);
                }
            }
            Statement::Let {
                value, else_block, ..
            } => {
                if let Expression::Block { statements, .. } = value {
                    for s in statements {
                        Self::detect_match_scrutinee_reuse_stmt(s, counter, analysis);
                    }
                }
                if let Some(e) = else_block {
                    for s in e {
                        Self::detect_match_scrutinee_reuse_stmt(s, counter, analysis);
                    }
                }
            }
            Statement::Defer { statement, .. } => {
                Self::detect_match_scrutinee_reuse_stmt(statement, counter, analysis);
            }
            _ => {}
        }
    }

    fn record_match_scrutinee_arg_clones(
        value: &Expression,
        arms: &[crate::parser::MatchArm],
        idx: usize,
        analysis: &mut AutoCloneAnalysis,
    ) {
        if let Expression::Identifier { name, .. } = value {
            let reused = arms
                .iter()
                .any(|arm| Self::match_arm_reuses_binding(arm.body, name));
            if reused {
                analysis
                    .clone_sites
                    .insert((name.clone(), idx), CloneReason::MovedButUsedLater);
            }
        } else if let Expression::Call { arguments, .. } = value {
            for (_label, arg) in arguments {
                if let Expression::Identifier { name, .. } = arg {
                    let reused = arms
                        .iter()
                        .any(|arm| Self::match_arm_reuses_binding(arm.body, name));
                    if reused {
                        analysis
                            .clone_sites
                            .insert((name.clone(), idx), CloneReason::MovedButUsedLater);
                    }
                }
            }
        } else if let Expression::MethodCall { arguments, .. } = value {
            for (_label, arg) in arguments {
                if let Expression::Identifier { name, .. } = arg {
                    let reused = arms
                        .iter()
                        .any(|arm| Self::match_arm_reuses_binding(arm.body, name));
                    if reused {
                        analysis
                            .clone_sites
                            .insert((name.clone(), idx), CloneReason::MovedButUsedLater);
                    }
                }
            }
        }
    }
}
