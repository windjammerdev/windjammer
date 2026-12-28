//! Uses of a parameter inside string runtime modules.

use crate::analyzer::Analyzer;
use crate::parser::{Expression, Statement, Type};

impl<'ast> Analyzer<'ast> {
    fn block_uses_param_in_string_runtime_module(
        &self,
        param_name: &str,
        block: &[&Statement],
    ) -> bool {
        block
            .iter()
            .any(|s| self.statement_uses_param_in_string_runtime_module(param_name, s))
    }

    pub(super) fn statement_uses_param_in_string_runtime_module(
        &self,
        param_name: &str,
        stmt: &Statement,
    ) -> bool {
        match stmt {
            Statement::Expression { expr, .. } => {
                self.expr_uses_param_in_string_runtime_module(param_name, expr)
            }
            Statement::Let { value, .. } => {
                self.expr_uses_param_in_string_runtime_module(param_name, value)
            }
            Statement::Assignment { target, value, .. } => {
                self.expr_uses_param_in_string_runtime_module(param_name, target)
                    || self.expr_uses_param_in_string_runtime_module(param_name, value)
            }
            Statement::If {
                condition,
                then_block,
                else_block,
                ..
            } => {
                self.expr_uses_param_in_string_runtime_module(param_name, condition)
                    || self.block_uses_param_in_string_runtime_module(param_name, then_block)
                    || else_block.as_ref().is_some_and(|b| {
                        self.block_uses_param_in_string_runtime_module(param_name, b)
                    })
            }
            Statement::While {
                condition, body, ..
            } => {
                self.expr_uses_param_in_string_runtime_module(param_name, condition)
                    || self.block_uses_param_in_string_runtime_module(param_name, body)
            }
            Statement::For { body, .. } => {
                self.block_uses_param_in_string_runtime_module(param_name, body)
            }
            Statement::Return {
                value: Some(expr), ..
            } => self.expr_uses_param_in_string_runtime_module(param_name, expr),
            Statement::Match { value, arms, .. } => {
                self.expr_uses_param_in_string_runtime_module(param_name, value)
                    || arms.iter().any(|arm| {
                        self.expr_uses_param_in_string_runtime_module(param_name, arm.body)
                    })
            }
            _ => false,
        }
    }

    fn expr_uses_param_in_string_runtime_module(
        &self,
        param_name: &str,
        expr: &Expression,
    ) -> bool {
        match expr {
            Expression::Call {
                function,
                arguments,
                ..
            } => {
                let is_strings = self.call_expr_is_string_runtime(function);
                for (_, arg) in arguments {
                    if self.expr_is_param_or_ref_to_param(param_name, arg) && is_strings {
                        return true;
                    }
                    if self.expr_uses_param_in_string_runtime_module(param_name, arg) {
                        return true;
                    }
                }
                false
            }
            Expression::MethodCall {
                object,
                method,
                arguments,
                ..
            } => {
                let reg = super::SignatureRegistry::stdlib();
                if self.expr_is_param_or_ref_to_param(param_name, object)
                    && Self::method_is_string_runtime(method, Some("String"), reg)
                {
                    return true;
                }
                for (_, arg) in arguments {
                    if self.expr_is_param_or_ref_to_param(param_name, arg)
                        && (crate::analyzer::stdlib_method_traits::method_is_string_search_qualified(
                            method,
                            Some("String"),
                            reg,
                        )
                            || Self::method_is_string_runtime(method, Some("String"), reg))
                    {
                        return true;
                    }
                    if self.expr_uses_param_in_string_runtime_module(param_name, arg) {
                        return true;
                    }
                }
                false
            }
            Expression::Binary { left, right, .. } => {
                self.expr_uses_param_in_string_runtime_module(param_name, left)
                    || self.expr_uses_param_in_string_runtime_module(param_name, right)
            }
            Expression::Unary { operand, .. } => {
                self.expr_uses_param_in_string_runtime_module(param_name, operand)
            }
            Expression::Block { statements, .. } => {
                self.block_uses_param_in_string_runtime_module(param_name, statements)
            }
            _ => false,
        }
    }

    pub(super) fn call_expr_is_string_runtime(&self, function: &Expression) -> bool {
        match function {
            Expression::Identifier { name, .. } => Self::qualified_name_is_string_runtime(name),
            Expression::FieldAccess { object, field, .. } => {
                if let Expression::Identifier { name, .. } = &**object {
                    Self::qualified_name_is_string_runtime(&format!("{name}.{field}"))
                } else {
                    false
                }
            }
            _ => false,
        }
    }

    fn method_is_string_runtime(
        method: &str,
        receiver_type: Option<&str>,
        registry: &super::SignatureRegistry,
    ) -> bool {
        crate::analyzer::stdlib_method_traits::method_is_string_runtime_qualified(
            method,
            receiver_type,
            registry,
        )
    }

    fn qualified_name_is_string_runtime(name: &str) -> bool {
        name.starts_with("strings::")
            || name.starts_with("std::strings::")
            || name.split("::").next() == Some("strings")
    }

    /// Callee string param uses &String (Borrowed + not Phase-2 &str).
    pub(super) fn callee_string_param_uses_rust_string_ref(
        &self,
        sig: &crate::analyzer::FunctionSignature,
        arg_idx: usize,
        param_type: &Type,
        _method: &str,
    ) -> bool {
        // Owned formals are never `&String` — signature ownership is authoritative.
        if matches!(
            sig.param_ownership_for_arg(arg_idx),
            Some(crate::analyzer::OwnershipMode::Owned)
        ) {
            return false;
        }
        self.is_windjammer_string_param_type(param_type)
            && !self.is_phase2_str_ref_param_type(param_type)
            && sig
                .param_ownership_for_arg(arg_idx)
                .is_some_and(|o| matches!(o, crate::analyzer::OwnershipMode::Borrowed))
    }
}
