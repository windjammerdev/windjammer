//! Whether an expression is, or mentions, a parameter.

use crate::analyzer::Analyzer;
use crate::parser::Expression;

impl<'ast> Analyzer<'ast> {
    pub(super) fn expr_is_bare_param(&self, param_name: &str, expr: &Expression) -> bool {
        matches!(expr, Expression::Identifier { name, .. } if name == param_name)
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
