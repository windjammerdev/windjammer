//! Forwarding a parameter to string runtime modules that take a reference, or to owned pass-through.

use crate::analyzer::Analyzer;
use crate::parser::{FunctionDecl, Statement};

impl<'ast> Analyzer<'ast> {
    /// Module-level params that must stay owned `String` (not &str) block str_ref optimization.
    pub(super) fn module_param_blocks_str_ref_optimization(
        &self,
        param_name: &str,
        body: &[&Statement],
        registry: &super::SignatureRegistry,
        func: &FunctionDecl,
    ) -> bool {
        for stmt in body {
            if self.statement_forwards_param_as_owned_pass_through(param_name, stmt, registry, func)
            {
                return true;
            }
        }
        false
    }

    /// `db.connect(url)` / `conn.query(sql, …)` — runtime AsRef<&str> APIs. Keep owned
    /// WJ `string` formals so call sites emit `&url` (std_db_call_site_borrow_test).
    ///
    /// Also used by free-function ownership inference: AsRef-only forwards must keep
    /// owned `String` at the API boundary so callers pass by value (`parse_vertex_line(line)`),
    /// while the callee body borrows into runtime AsRef APIs.
    pub(crate) fn param_only_forwarded_to_asref_str_runtime_modules(
        &self,
        param_name: &str,
        body: &[&Statement],
        func: &FunctionDecl,
    ) -> bool {
        let mut saw = false;
        for stmt in body {
            if !self.statement_asref_runtime_forward(param_name, stmt, &mut saw, func) {
                return false;
            }
        }
        saw
    }

    pub(super) fn statement_asref_runtime_forward(
        &self,
        param_name: &str,
        stmt: &Statement,
        saw: &mut bool,
        func: &FunctionDecl,
    ) -> bool {
        match stmt {
            Statement::Expression { expr, .. }
            | Statement::Return {
                value: Some(expr), ..
            } => self.expr_asref_runtime_forward(param_name, expr, saw, func),
            Statement::Let {
                value, else_block, ..
            } => {
                self.expr_asref_runtime_forward(param_name, value, saw, func)
                    && else_block.as_ref().is_none_or(|b| {
                        b.iter()
                            .all(|s| self.statement_asref_runtime_forward(param_name, s, saw, func))
                    })
            }
            Statement::If {
                condition,
                then_block,
                else_block,
                ..
            } => {
                self.expr_asref_runtime_forward(param_name, condition, saw, func)
                    && then_block
                        .iter()
                        .all(|s| self.statement_asref_runtime_forward(param_name, s, saw, func))
                    && else_block.as_ref().is_none_or(|b| {
                        b.iter()
                            .all(|s| self.statement_asref_runtime_forward(param_name, s, saw, func))
                    })
            }
            Statement::Match { value, arms, .. } => {
                self.expr_asref_runtime_forward(param_name, value, saw, func)
                    && arms
                        .iter()
                        .all(|arm| self.expr_asref_runtime_forward(param_name, arm.body, saw, func))
            }
            Statement::While {
                body, condition, ..
            } => {
                self.expr_asref_runtime_forward(param_name, condition, saw, func)
                    && body
                        .iter()
                        .all(|s| self.statement_asref_runtime_forward(param_name, s, saw, func))
            }
            Statement::For { body, .. } | Statement::Loop { body, .. } => body
                .iter()
                .all(|s| self.statement_asref_runtime_forward(param_name, s, saw, func)),
            _ => true,
        }
    }

    pub(super) fn statement_forwards_param_as_owned_pass_through(
        &self,
        param_name: &str,
        stmt: &Statement,
        registry: &super::SignatureRegistry,
        func: &FunctionDecl,
    ) -> bool {
        match stmt {
            Statement::Return {
                value: Some(expr), ..
            } => {
                // Identity return (`return message`) or owned forward (`return error_json(message)`).
                self.expr_is_param_or_ref_to_param(param_name, expr)
                    || self
                        .expr_forwards_param_as_owned_pass_through(param_name, expr, registry, func)
            }
            Statement::Expression { expr, .. } => {
                self.expr_forwards_param_as_owned_pass_through(param_name, expr, registry, func)
            }
            Statement::Let { value, .. } => {
                self.expr_forwards_param_as_owned_pass_through(param_name, value, registry, func)
            }
            Statement::If {
                then_block,
                else_block,
                ..
            } => {
                then_block.iter().any(|s| {
                    self.statement_forwards_param_as_owned_pass_through(
                        param_name, s, registry, func,
                    )
                }) || else_block.as_ref().is_some_and(|b| {
                    b.iter().any(|s| {
                        self.statement_forwards_param_as_owned_pass_through(
                            param_name, s, registry, func,
                        )
                    })
                })
            }
            Statement::Match { arms, .. } => arms.iter().any(|arm| {
                self.expr_forwards_param_as_owned_pass_through(param_name, arm.body, registry, func)
            }),
            _ => false,
        }
    }

    /// Module-level plain `string` params stay owned when only forwarded to
    /// non-string-runtime callees (collections, domain helpers, etc.).
    #[allow(dead_code)]
    fn module_param_keeps_owned_string_api(
        &self,
        param_name: &str,
        body: &[&Statement],
        _registry: &super::SignatureRegistry,
    ) -> bool {
        for stmt in body {
            if self.statement_uses_param_in_string_runtime_module(param_name, stmt) {
                return false;
            }
        }
        true
    }
}
