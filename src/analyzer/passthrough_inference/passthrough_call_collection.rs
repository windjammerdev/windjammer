//! Collects calls that forward a parameter to another function.

use crate::analyzer::callee_links::CalleeForm;
use crate::analyzer::Analyzer;
use crate::ir::local_scope::LocalCallees;
use crate::parser::*;

impl<'ast> Analyzer<'ast> {
    /// Helper: Collect all function calls where param is passed as an argument
    /// Returns (function_name, argument_position, is_self_field_call, form)
    pub(crate) fn collect_passthrough_calls(
        &self,
        param_name: &str,
        body: &[&'ast Statement<'ast>],
        func: &FunctionDecl<'ast>,
        results: &mut Vec<(String, usize, bool, CalleeForm)>,
    ) {
        // Calls of `func`'s local bindings are not forwards to a registered function (see `LocalCallees`).
        let locals = LocalCallees::of_function(func);
        let locals = &locals;
        for stmt in body {
            self.collect_passthrough_from_stmt(param_name, stmt, func, locals, results);
        }
    }

    pub(crate) fn collect_passthrough_from_stmt(
        &self,
        param_name: &str,
        stmt: &Statement,
        func: &FunctionDecl<'ast>,
        locals: &LocalCallees,
        results: &mut Vec<(String, usize, bool, CalleeForm)>,
    ) {
        match stmt {
            Statement::Expression {
                expr: expression, ..
            } => {
                self.collect_passthrough_from_expr(param_name, expression, func, locals, results);
            }
            Statement::Let { value, .. } => {
                self.collect_passthrough_from_expr(param_name, value, func, locals, results);
            }
            Statement::Return { value, .. } => {
                if let Some(expr) = value {
                    self.collect_passthrough_from_expr(param_name, expr, func, locals, results);
                }
            }
            Statement::If {
                condition,
                then_block,
                else_block,
                ..
            } => {
                self.collect_passthrough_from_expr(param_name, condition, func, locals, results);
                for stmt in then_block {
                    self.collect_passthrough_from_stmt(param_name, stmt, func, locals, results);
                }
                if let Some(else_stmts) = else_block {
                    for stmt in else_stmts {
                        self.collect_passthrough_from_stmt(param_name, stmt, func, locals, results);
                    }
                }
            }
            Statement::While {
                condition,
                body: while_body,
                ..
            } => {
                self.collect_passthrough_from_expr(param_name, condition, func, locals, results);
                for stmt in while_body {
                    self.collect_passthrough_from_stmt(param_name, stmt, func, locals, results);
                }
            }
            Statement::For {
                iterable,
                body: for_body,
                ..
            } => {
                self.collect_passthrough_from_expr(param_name, iterable, func, locals, results);
                for stmt in for_body {
                    self.collect_passthrough_from_stmt(param_name, stmt, func, locals, results);
                }
            }
            Statement::Loop { body, .. } => {
                for stmt in body {
                    self.collect_passthrough_from_stmt(param_name, stmt, func, locals, results);
                }
            }
            Statement::Match { value, arms, .. } => {
                self.collect_passthrough_from_expr(param_name, value, func, locals, results);
                for arm in arms {
                    if let Some(guard) = arm.guard {
                        self.collect_passthrough_from_expr(
                            param_name, guard, func, locals, results,
                        );
                    }
                    self.collect_passthrough_from_expr(param_name, arm.body, func, locals, results);
                }
            }
            Statement::Assignment { value, .. } => {
                self.collect_passthrough_from_expr(param_name, value, func, locals, results);
            }
            _ => {}
        }
    }
}
