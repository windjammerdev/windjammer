//! Whether a parameter appears only as a call argument.

use crate::analyzer::Analyzer;
use crate::parser::{Expression, Statement};

impl<'ast> Analyzer<'ast> {
    fn stmt_param_uses_only_in_call_args(
        &self,
        param_name: &str,
        stmt: &Statement,
        saw_use: &mut bool,
    ) -> bool {
        match stmt {
            Statement::Return {
                value: Some(expr), ..
            }
            | Statement::Expression { expr, .. }
            | Statement::Let { value: expr, .. } => {
                self.expr_param_uses_only_in_call_args(param_name, expr, saw_use)
            }
            Statement::Assignment { value, .. } => {
                self.expr_param_uses_only_in_call_args(param_name, value, saw_use)
            }
            Statement::If {
                then_block,
                else_block,
                ..
            } => {
                then_block
                    .iter()
                    .all(|s| self.stmt_param_uses_only_in_call_args(param_name, s, saw_use))
                    && else_block.as_ref().is_none_or(|b| {
                        b.iter()
                            .all(|s| self.stmt_param_uses_only_in_call_args(param_name, s, saw_use))
                    })
            }
            Statement::While { body, .. }
            | Statement::For { body, .. }
            | Statement::Loop { body, .. } => body
                .iter()
                .all(|s| self.stmt_param_uses_only_in_call_args(param_name, s, saw_use)),
            _ => true,
        }
    }

    fn expr_param_uses_only_in_call_args(
        &self,
        param_name: &str,
        expr: &Expression,
        saw_use: &mut bool,
    ) -> bool {
        match expr {
            Expression::Identifier { name, .. } if name == param_name => {
                *saw_use = true;
                false
            }
            Expression::Call { arguments, .. } => arguments.iter().all(|(_, arg)| {
                if self.expr_is_bare_param(param_name, arg) {
                    *saw_use = true;
                    true
                } else {
                    !self.expr_contains_bare_param(param_name, arg)
                }
            }),
            Expression::MethodCall {
                arguments, object, ..
            } => {
                let object_ok = if self.expr_is_bare_param(param_name, object) {
                    *saw_use = true;
                    false
                } else {
                    !self.expr_contains_bare_param(param_name, object)
                };
                object_ok
                    && arguments.iter().all(|(_, arg)| {
                        if self.expr_is_bare_param(param_name, arg) {
                            *saw_use = true;
                            true
                        } else {
                            !self.expr_contains_bare_param(param_name, arg)
                        }
                    })
            }
            Expression::Unary { operand, .. } => {
                !self.expr_contains_bare_param(param_name, operand)
            }
            Expression::Binary { left, right, .. } => {
                !self.expr_contains_bare_param(param_name, left)
                    && !self.expr_contains_bare_param(param_name, right)
            }
            Expression::Block { statements, .. } => statements
                .iter()
                .all(|s| self.stmt_param_uses_only_in_call_args(param_name, s, saw_use)),
            _ => !self.expr_contains_bare_param(param_name, expr),
        }
    }

    pub(super) fn expr_is_bare_param(&self, param_name: &str, expr: &Expression) -> bool {
        matches!(expr, Expression::Identifier { name, .. } if name == param_name)
    }

    pub(super) fn expr_contains_bare_param(&self, param_name: &str, expr: &Expression) -> bool {
        match expr {
            Expression::Identifier { name, .. } => name == param_name,
            Expression::Call {
                arguments,
                function,
                ..
            } => {
                self.expr_contains_bare_param(param_name, function)
                    || arguments
                        .iter()
                        .any(|(_, arg)| self.expr_contains_bare_param(param_name, arg))
            }
            Expression::MethodCall {
                arguments, object, ..
            } => {
                self.expr_contains_bare_param(param_name, object)
                    || arguments
                        .iter()
                        .any(|(_, arg)| self.expr_contains_bare_param(param_name, arg))
            }
            Expression::Unary { operand, .. } => self.expr_contains_bare_param(param_name, operand),
            Expression::Binary { left, right, .. } => {
                self.expr_contains_bare_param(param_name, left)
                    || self.expr_contains_bare_param(param_name, right)
            }
            Expression::Block { statements, .. } => statements.iter().any(|s| match s {
                Statement::Expression { expr, .. } => {
                    self.expr_contains_bare_param(param_name, expr)
                }
                _ => false,
            }),
            _ => false,
        }
    }

    pub(super) fn expr_mentions_param(&self, param_name: &str, expr: &Expression) -> bool {
        match expr {
            Expression::Identifier { name, .. } => name == param_name,
            Expression::Unary { operand, .. }
            | Expression::FieldAccess {
                object: operand, ..
            }
            | Expression::TryOp { expr: operand, .. }
            | Expression::Await { expr: operand, .. }
            | Expression::Cast { expr: operand, .. } => {
                self.expr_mentions_param(param_name, operand)
            }
            Expression::Binary { left, right, .. } => {
                self.expr_mentions_param(param_name, left)
                    || self.expr_mentions_param(param_name, right)
            }
            Expression::Call {
                function,
                arguments,
                ..
            } => {
                self.expr_mentions_param(param_name, function)
                    || arguments
                        .iter()
                        .any(|(_, a)| self.expr_mentions_param(param_name, a))
            }
            Expression::MethodCall {
                object, arguments, ..
            } => {
                self.expr_mentions_param(param_name, object)
                    || arguments
                        .iter()
                        .any(|(_, a)| self.expr_mentions_param(param_name, a))
            }
            Expression::MacroInvocation { args, .. } => {
                args.iter().any(|a| self.expr_mentions_param(param_name, a))
            }
            Expression::StructLiteral { fields, .. } => fields
                .iter()
                .any(|(_, e)| self.expr_mentions_param(param_name, e)),
            Expression::Tuple { elements, .. } => elements
                .iter()
                .any(|e| self.expr_mentions_param(param_name, e)),
            _ => false,
        }
    }
}
