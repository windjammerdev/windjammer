//! Detects parameters used only through field access.

use crate::analyzer::Analyzer;
use crate::parser::*;

impl<'ast> Analyzer<'ast> {
    pub(super) fn check_field_only_param_use_stmt(
        &self,
        param_name: &str,
        stmt: &Statement,
        in_field_chain: bool,
        any_use: &mut bool,
        bad_use: &mut bool,
    ) {
        if *bad_use {
            return;
        }
        match stmt {
            Statement::Let { value: expr, .. } => {
                // `let x = param.field` moves the field — not readonly projection.
                if Self::expr_is_field_move_from_param(param_name, expr) {
                    *any_use = true;
                    *bad_use = true;
                    return;
                }
                self.check_field_only_param_use_expr(
                    param_name,
                    expr,
                    in_field_chain,
                    any_use,
                    bad_use,
                );
            }
            Statement::Expression { expr, .. }
            | Statement::Return {
                value: Some(expr), ..
            } => {
                self.check_field_only_param_use_expr(
                    param_name,
                    expr,
                    in_field_chain,
                    any_use,
                    bad_use,
                );
            }
            Statement::If {
                condition,
                then_block,
                else_block,
                ..
            } => {
                self.check_field_only_param_use_expr(
                    param_name,
                    condition,
                    in_field_chain,
                    any_use,
                    bad_use,
                );
                for s in then_block {
                    self.check_field_only_param_use_stmt(
                        param_name,
                        s,
                        in_field_chain,
                        any_use,
                        bad_use,
                    );
                }
                if let Some(else_block) = else_block {
                    for s in else_block {
                        self.check_field_only_param_use_stmt(
                            param_name,
                            s,
                            in_field_chain,
                            any_use,
                            bad_use,
                        );
                    }
                }
            }
            Statement::Match { value, arms, .. } => {
                self.check_field_only_param_use_expr(
                    param_name,
                    value,
                    in_field_chain,
                    any_use,
                    bad_use,
                );
                for arm in arms {
                    if let Some(guard) = arm.guard {
                        self.check_field_only_param_use_expr(
                            param_name,
                            guard,
                            in_field_chain,
                            any_use,
                            bad_use,
                        );
                    }
                    self.check_field_only_param_use_expr(
                        param_name,
                        arm.body,
                        in_field_chain,
                        any_use,
                        bad_use,
                    );
                }
            }
            Statement::While {
                condition, body, ..
            } => {
                self.check_field_only_param_use_expr(
                    param_name,
                    condition,
                    in_field_chain,
                    any_use,
                    bad_use,
                );
                for s in body {
                    self.check_field_only_param_use_stmt(
                        param_name,
                        s,
                        in_field_chain,
                        any_use,
                        bad_use,
                    );
                }
            }
            Statement::For { iterable, body, .. } => {
                self.check_field_only_param_use_expr(
                    param_name,
                    iterable,
                    in_field_chain,
                    any_use,
                    bad_use,
                );
                for s in body {
                    self.check_field_only_param_use_stmt(
                        param_name,
                        s,
                        in_field_chain,
                        any_use,
                        bad_use,
                    );
                }
            }
            _ => {}
        }
    }

    fn check_field_only_param_use_expr(
        &self,
        param_name: &str,
        expr: &Expression,
        in_field_chain: bool,
        any_use: &mut bool,
        bad_use: &mut bool,
    ) {
        if *bad_use {
            return;
        }
        match expr {
            Expression::Identifier { name, .. } if name == param_name => {
                *any_use = true;
                if !in_field_chain {
                    *bad_use = true;
                }
            }
            Expression::FieldAccess { object, .. } => {
                if self.expr_is_identifier(object, param_name) {
                    *any_use = true;
                } else {
                    self.check_field_only_param_use_expr(
                        param_name,
                        object,
                        in_field_chain,
                        any_use,
                        bad_use,
                    );
                }
            }
            Expression::Index { object, index, .. } => {
                let object_is_param = self.expr_is_identifier(object, param_name);
                self.check_field_only_param_use_expr(
                    param_name,
                    object,
                    in_field_chain,
                    any_use,
                    bad_use,
                );
                self.check_field_only_param_use_expr(
                    param_name,
                    index,
                    in_field_chain,
                    any_use,
                    bad_use,
                );
                if object_is_param {
                    *bad_use = true;
                }
            }
            Expression::MethodCall {
                object, arguments, ..
            } => {
                if self.expr_is_identifier(object, param_name) {
                    *any_use = true;
                    *bad_use = true;
                    return;
                }
                self.check_field_only_param_use_expr(
                    param_name,
                    object,
                    in_field_chain,
                    any_use,
                    bad_use,
                );
                for (_, arg) in arguments {
                    if self.expr_is_identifier(arg, param_name) {
                        *any_use = true;
                        *bad_use = true;
                        return;
                    }
                    self.check_field_only_param_use_expr(
                        param_name,
                        arg,
                        in_field_chain,
                        any_use,
                        bad_use,
                    );
                }
            }
            Expression::Call {
                function,
                arguments,
                ..
            } => {
                for (_, arg) in arguments {
                    if self.expr_is_identifier(arg, param_name) {
                        *any_use = true;
                        *bad_use = true;
                        return;
                    }
                }
                self.check_field_only_param_use_expr(
                    param_name,
                    function,
                    in_field_chain,
                    any_use,
                    bad_use,
                );
                for (_, arg) in arguments {
                    self.check_field_only_param_use_expr(
                        param_name,
                        arg,
                        in_field_chain,
                        any_use,
                        bad_use,
                    );
                }
            }
            Expression::Unary { operand, .. } | Expression::TryOp { expr: operand, .. } => {
                self.check_field_only_param_use_expr(
                    param_name,
                    operand,
                    in_field_chain,
                    any_use,
                    bad_use,
                );
            }
            Expression::Binary {
                left, right, op, ..
            } => {
                // String concat (`+`) of `param.field` consumes projected non-Copy data
                // (`deps.tag + ":"` → keep owned AppDeps). Numeric ops on Copy fields
                // (`a.x - b.x`) stay readonly field-chain usage → borrowed Body.
                use crate::parser::ast::operators::BinaryOp;
                if matches!(op, BinaryOp::Add) {
                    self.check_field_only_binary_operand(param_name, left, any_use, bad_use);
                    self.check_field_only_binary_operand(param_name, right, any_use, bad_use);
                } else {
                    self.check_field_only_param_use_expr(
                        param_name,
                        left,
                        in_field_chain,
                        any_use,
                        bad_use,
                    );
                    self.check_field_only_param_use_expr(
                        param_name,
                        right,
                        in_field_chain,
                        any_use,
                        bad_use,
                    );
                }
            }
            Expression::Tuple { elements, .. } => {
                for e in elements {
                    self.check_field_only_param_use_expr(
                        param_name,
                        e,
                        in_field_chain,
                        any_use,
                        bad_use,
                    );
                }
            }
            Expression::Block { statements, .. } => {
                for stmt in statements {
                    self.check_field_only_param_use_stmt(
                        param_name,
                        stmt,
                        in_field_chain,
                        any_use,
                        bad_use,
                    );
                }
            }
            _ => {}
        }
    }

    /// Binary operands that read `param.field` (not `param.field.method()`) consume the
    /// projected value — composition helpers like `deps.tag + ":"` must keep owned formals.
    fn check_field_only_binary_operand(
        &self,
        param_name: &str,
        expr: &Expression,
        any_use: &mut bool,
        bad_use: &mut bool,
    ) {
        if *bad_use {
            return;
        }
        match expr {
            Expression::FieldAccess { object, .. } | Expression::Index { object, .. }
                if self.expr_is_identifier(object, param_name)
                    || Self::field_chain_mentions_param(object, param_name) =>
            {
                *any_use = true;
                *bad_use = true;
            }
            _ => {
                self.check_field_only_param_use_expr(param_name, expr, false, any_use, bad_use);
            }
        }
    }

    fn field_chain_mentions_param(expr: &Expression, name: &str) -> bool {
        match expr {
            Expression::Identifier { name: n, .. } => n == name,
            Expression::FieldAccess { object, .. }
            | Expression::Index { object, .. }
            | Expression::Unary {
                operand: object, ..
            }
            | Expression::TryOp { expr: object, .. }
            | Expression::Await { expr: object, .. }
            | Expression::Cast { expr: object, .. } => {
                Self::field_chain_mentions_param(object, name)
            }
            _ => false,
        }
    }
}
