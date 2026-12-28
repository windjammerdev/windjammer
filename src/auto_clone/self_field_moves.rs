//! Detection of moves out of self fields.

use super::AutoCloneAnalysis;
use crate::parser::*;

impl AutoCloneAnalysis {
    /// Owned-self field moves in the body (`let` or struct-lit wither).
    pub(super) fn stmts_contain_owned_self_field_move(statements: &[&Statement]) -> bool {
        Self::stmts_contain_self_field_move_let(statements)
    }

    /// `let x = self.field` (one-level) is an owned-self field move (analyzer 2.5).
    /// Nested `self.start.bytes` stays a `&self` extract and still always-clones.
    fn stmts_contain_self_field_move_let(statements: &[&Statement]) -> bool {
        for stmt in statements {
            match stmt {
                Statement::Let { value, .. }
                | Statement::Expression { expr: value, .. }
                | Statement::Return {
                    value: Some(value), ..
                }
                | Statement::Assignment { value, .. } => {
                    if Self::expr_contains_self_field_move(value) {
                        return true;
                    }
                }
                Statement::If {
                    then_block,
                    else_block,
                    ..
                } => {
                    if Self::stmts_contain_self_field_move_let(then_block) {
                        return true;
                    }
                    if else_block
                        .as_ref()
                        .is_some_and(|b| Self::stmts_contain_self_field_move_let(b))
                    {
                        return true;
                    }
                }
                Statement::While { body, .. }
                | Statement::For { body, .. }
                | Statement::Loop { body, .. } => {
                    if Self::stmts_contain_self_field_move_let(body) {
                        return true;
                    }
                }
                Statement::Match { arms, .. } => {
                    for arm in arms {
                        if let Expression::Block { statements, .. } = arm.body {
                            if Self::stmts_contain_self_field_move_let(statements) {
                                return true;
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        false
    }

    /// `Vox::new(self.scene)` / `Builder { graph: self.graph }` are owned-self
    // field moves, same as a let.
    fn expr_contains_self_field_move(expr: &Expression) -> bool {
        if Self::expr_is_self_field_move(expr) {
            return true;
        }
        match expr {
            Expression::Call { arguments, .. } | Expression::MethodCall { arguments, .. } => {
                arguments
                    .iter()
                    .any(|(_, arg)| Self::expr_contains_self_field_move(arg))
            }
            Expression::StructLiteral { fields, .. } => fields
                .iter()
                .any(|(_, value)| Self::expr_contains_self_field_move(value)),
            Expression::Block { statements, .. } => {
                Self::stmts_contain_self_field_move_let(statements)
            }
            Expression::Binary { left, right, .. } => {
                Self::expr_contains_self_field_move(left)
                    || Self::expr_contains_self_field_move(right)
            }
            Expression::Unary { operand, .. } | Expression::TryOp { expr: operand, .. } => {
                Self::expr_contains_self_field_move(operand)
            }
            _ => false,
        }
    }
}
