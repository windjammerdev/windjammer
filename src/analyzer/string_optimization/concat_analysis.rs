//! Whether a parameter is concatenated into a string.

use crate::analyzer::Analyzer;
use crate::parser::{Expression, Literal, Statement};

impl<'ast> Analyzer<'ast> {
    /// `let v = <if/match/block>` where `param_name` is a bare tail value of a branch.
    pub(crate) fn param_is_branch_value_of_let(param_name: &str, body: &[&Statement]) -> bool {
        fn stmt_tail(name: &str, stmts: &[&Statement]) -> bool {
            match stmts.last() {
                Some(Statement::Expression { expr, .. }) => expr_tail(name, expr),
                Some(Statement::If {
                    then_block,
                    else_block,
                    ..
                }) => {
                    stmt_tail(name, then_block)
                        || else_block.as_ref().is_some_and(|b| stmt_tail(name, b))
                }
                Some(Statement::Match { arms, .. }) => arms.iter().any(|a| expr_tail(name, a.body)),
                _ => false,
            }
        }
        fn expr_tail(name: &str, e: &Expression) -> bool {
            match e {
                Expression::Identifier { name: n, .. } => n == name,
                Expression::Block { statements, .. } => stmt_tail(name, statements),
                _ => false,
            }
        }
        fn in_stmts(name: &str, stmts: &[&Statement]) -> bool {
            stmts.iter().any(|s| match s {
                Statement::Let { value, .. } => {
                    matches!(value, Expression::Block { .. }) && expr_tail(name, value)
                }
                Statement::If {
                    then_block,
                    else_block,
                    ..
                } => {
                    in_stmts(name, then_block)
                        || else_block.as_ref().is_some_and(|b| in_stmts(name, b))
                }
                _ => false,
            })
        }
        in_stmts(param_name, body)
    }

    /// True when `param_name` appears as the LHS of a `+` binary expression
    /// (string concatenation consumes the LHS — needs owned String, not &str).
    pub(crate) fn param_is_string_concat_lhs(&self, param_name: &str, body: &[&Statement]) -> bool {
        body.iter()
            .any(|stmt| self.stmt_has_param_as_concat_lhs(param_name, stmt))
    }

    fn stmt_has_param_as_concat_lhs(&self, param_name: &str, stmt: &Statement) -> bool {
        match stmt {
            Statement::Expression { expr, .. }
            | Statement::Return {
                value: Some(expr), ..
            } => self.expr_has_param_as_concat_lhs(param_name, expr),
            Statement::Let { value, .. } => self.expr_has_param_as_concat_lhs(param_name, value),
            Statement::If {
                condition,
                then_block,
                else_block,
                ..
            } => {
                self.expr_has_param_as_concat_lhs(param_name, condition)
                    || then_block
                        .iter()
                        .any(|s| self.stmt_has_param_as_concat_lhs(param_name, s))
                    || else_block.as_ref().is_some_and(|b| {
                        b.iter()
                            .any(|s| self.stmt_has_param_as_concat_lhs(param_name, s))
                    })
            }
            _ => false,
        }
    }

    fn expr_has_param_as_concat_lhs(&self, param_name: &str, expr: &Expression) -> bool {
        match expr {
            Expression::Binary {
                left, right, op, ..
            } => {
                if matches!(op, crate::parser::BinaryOp::Add) {
                    if let Expression::Identifier { name, .. } = &**left {
                        if name == param_name && !Self::expr_is_empty_string_literal(right) {
                            return true;
                        }
                    }
                }
                self.expr_has_param_as_concat_lhs(param_name, left)
                    || self.expr_has_param_as_concat_lhs(param_name, right)
            }
            _ => false,
        }
    }

    /// Param appears in a string `+` expression (either operand). Test-only: no production caller.
    #[cfg(test)]
    pub(crate) fn param_used_in_string_concat_expression(
        &self,
        param_name: &str,
        body: &[&Statement],
    ) -> bool {
        body.iter()
            .any(|stmt| self.stmt_uses_param_in_string_concat(param_name, stmt))
    }

    /// Param used as a bare identifier in string `+` (consumed), not only via `&param`.
    pub(crate) fn param_used_bare_in_string_concat_expression(
        &self,
        param_name: &str,
        body: &[&Statement],
    ) -> bool {
        body.iter()
            .any(|stmt| self.stmt_uses_param_bare_in_string_concat(param_name, stmt))
    }

    /// `param + ""` / empty-append concat — codegen borrows for `format!`, does not consume.
    pub(crate) fn param_used_in_consuming_string_concat_expression(
        &self,
        param_name: &str,
        body: &[&Statement],
    ) -> bool {
        body.iter()
            .any(|stmt| self.stmt_uses_param_in_consuming_string_concat(param_name, stmt))
    }

    fn expr_is_empty_string_literal(expr: &Expression) -> bool {
        matches!(
            expr,
            Expression::Literal {
                value: Literal::String(s),
                ..
            } if s.is_empty()
        ) || matches!(
            expr,
            Expression::Binary {
                left,
                right,
                op,
                ..
            } if matches!(op, crate::parser::BinaryOp::Add)
                && (Self::expr_is_empty_string_literal(left)
                    || Self::expr_is_empty_string_literal(right))
        )
    }

    fn stmt_uses_param_in_consuming_string_concat(
        &self,
        param_name: &str,
        stmt: &Statement,
    ) -> bool {
        match stmt {
            Statement::Return {
                value: Some(expr), ..
            }
            | Statement::Expression { expr, .. }
            | Statement::Let { value: expr, .. } => {
                self.expr_uses_param_in_consuming_string_concat(param_name, expr)
            }
            Statement::If {
                then_block,
                else_block,
                ..
            } => {
                then_block
                    .iter()
                    .any(|s| self.stmt_uses_param_in_consuming_string_concat(param_name, s))
                    || else_block.as_ref().is_some_and(|b| {
                        b.iter()
                            .any(|s| self.stmt_uses_param_in_consuming_string_concat(param_name, s))
                    })
            }
            _ => false,
        }
    }

    fn expr_uses_param_in_consuming_string_concat(
        &self,
        param_name: &str,
        expr: &Expression,
    ) -> bool {
        match expr {
            Expression::Binary {
                left,
                right,
                op: crate::parser::BinaryOp::Add,
                ..
            } => {
                let readonly_append = (self.expr_is_bare_param(param_name, left)
                    && Self::expr_is_empty_string_literal(right))
                    || (self.expr_is_bare_param(param_name, right)
                        && Self::expr_is_empty_string_literal(left));
                if readonly_append {
                    false
                } else {
                    self.expr_is_bare_param(param_name, left)
                        || self.expr_is_bare_param(param_name, right)
                }
            }
            Expression::Binary { left, right, .. } => {
                self.expr_uses_param_in_consuming_string_concat(param_name, left)
                    || self.expr_uses_param_in_consuming_string_concat(param_name, right)
            }
            Expression::Call { arguments, .. } => arguments
                .iter()
                .any(|(_, arg)| self.expr_uses_param_in_consuming_string_concat(param_name, arg)),
            Expression::MethodCall {
                object, arguments, ..
            } => {
                self.expr_uses_param_in_consuming_string_concat(param_name, object)
                    || arguments.iter().any(|(_, arg)| {
                        self.expr_uses_param_in_consuming_string_concat(param_name, arg)
                    })
            }
            _ => false,
        }
    }

    fn stmt_uses_param_bare_in_string_concat(&self, param_name: &str, stmt: &Statement) -> bool {
        match stmt {
            Statement::Return {
                value: Some(expr), ..
            }
            | Statement::Expression { expr, .. }
            | Statement::Let { value: expr, .. } => {
                self.expr_uses_param_bare_in_string_concat(param_name, expr)
            }
            Statement::If {
                then_block,
                else_block,
                ..
            } => {
                then_block
                    .iter()
                    .any(|s| self.stmt_uses_param_bare_in_string_concat(param_name, s))
                    || else_block.as_ref().is_some_and(|b| {
                        b.iter()
                            .any(|s| self.stmt_uses_param_bare_in_string_concat(param_name, s))
                    })
            }
            _ => false,
        }
    }

    fn expr_uses_param_bare_in_string_concat(&self, param_name: &str, expr: &Expression) -> bool {
        match expr {
            Expression::Binary {
                left,
                right,
                op: crate::parser::BinaryOp::Add,
                ..
            } => {
                self.expr_is_bare_param(param_name, left)
                    || self.expr_is_bare_param(param_name, right)
            }
            Expression::Binary { left, right, .. } => {
                self.expr_uses_param_bare_in_string_concat(param_name, left)
                    || self.expr_uses_param_bare_in_string_concat(param_name, right)
            }
            _ => false,
        }
    }

    #[cfg(test)]
    fn stmt_uses_param_in_string_concat(&self, param_name: &str, stmt: &Statement) -> bool {
        match stmt {
            Statement::Return {
                value: Some(expr), ..
            }
            | Statement::Expression { expr, .. }
            | Statement::Let { value: expr, .. } => {
                self.expr_uses_param_in_string_concat(param_name, expr)
            }
            Statement::If {
                then_block,
                else_block,
                ..
            } => {
                then_block
                    .iter()
                    .any(|s| self.stmt_uses_param_in_string_concat(param_name, s))
                    || else_block.as_ref().is_some_and(|b| {
                        b.iter()
                            .any(|s| self.stmt_uses_param_in_string_concat(param_name, s))
                    })
            }
            _ => false,
        }
    }

    #[cfg(test)]
    fn expr_uses_param_in_string_concat(&self, param_name: &str, expr: &Expression) -> bool {
        match expr {
            Expression::Binary {
                left,
                right,
                op: crate::parser::BinaryOp::Add,
                ..
            } => {
                self.expr_contains_bare_param(param_name, left)
                    || self.expr_contains_bare_param(param_name, right)
            }
            Expression::Binary { left, right, .. } => {
                self.expr_uses_param_in_string_concat(param_name, left)
                    || self.expr_uses_param_in_string_concat(param_name, right)
            }
            _ => false,
        }
    }
}
