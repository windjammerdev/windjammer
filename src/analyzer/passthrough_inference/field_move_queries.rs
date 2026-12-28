//! Queries about field and index moves out of a parameter.

use crate::analyzer::{Analyzer, SignatureRegistry};
use crate::parser::*;
use std::collections::HashMap;

impl<'ast> Analyzer<'ast> {
    pub(in crate::analyzer) fn expr_is_identifier(&self, expr: &Expression, name: &str) -> bool {
        matches!(expr, Expression::Identifier { name: id, .. } if id == name)
    }

    /// True when `expr` moves `param.field` as a value (return/let/call arg).
    pub(in crate::analyzer) fn expr_is_field_move_from_param(
        param_name: &str,
        expr: &Expression,
    ) -> bool {
        Self::expr_has_field_move_from_param(param_name, expr, true)
    }

    fn expr_has_field_move_from_param(
        param_name: &str,
        expr: &Expression,
        value_position: bool,
    ) -> bool {
        match expr {
            Expression::FieldAccess { object, .. } => {
                if value_position {
                    matches!(**object, Expression::Identifier { ref name, .. } if name == param_name)
                        || Self::expr_has_field_move_from_param(param_name, object, true)
                } else {
                    false
                }
            }
            Expression::Index { object, index, .. } => {
                Self::expr_has_field_move_from_param(param_name, object, false)
                    || Self::expr_has_field_move_from_param(param_name, index, true)
            }
            Expression::Call { arguments, .. } => arguments
                .iter()
                .any(|(_, arg)| Self::expr_has_field_move_from_param(param_name, arg, true)),
            Expression::MethodCall {
                object, arguments, ..
            } => {
                Self::expr_has_field_move_from_param(param_name, object, false)
                    || arguments
                        .iter()
                        .any(|(_, arg)| Self::expr_has_field_move_from_param(param_name, arg, true))
            }
            Expression::StructLiteral { fields, .. } => fields
                .iter()
                .any(|(_, v)| Self::expr_has_field_move_from_param(param_name, v, true)),
            Expression::Tuple { elements, .. } | Expression::Array { elements, .. } => elements
                .iter()
                .any(|e| Self::expr_has_field_move_from_param(param_name, e, true)),
            Expression::Binary { left, right, .. } => {
                Self::expr_has_field_move_from_param(param_name, left, false)
                    || Self::expr_has_field_move_from_param(param_name, right, false)
            }
            Expression::Unary { operand, .. } => {
                Self::expr_has_field_move_from_param(param_name, operand, false)
            }
            Expression::TryOp { expr: operand, .. }
            | Expression::Await { expr: operand, .. }
            | Expression::Cast { expr: operand, .. }
            | Expression::AsyncCall { expr: operand, .. }
            | Expression::SpawnCall { expr: operand, .. }
            | Expression::Scope { body: operand, .. } => {
                Self::expr_has_field_move_from_param(param_name, operand, true)
            }
            Expression::Select { arms, .. } => arms.iter().any(|a| {
                a.source
                    .is_some_and(|s| Self::expr_has_field_move_from_param(param_name, s, false))
                    || Self::expr_has_field_move_from_param(param_name, a.body, true)
            }),
            _ => false,
        }
    }

    /// True when `expr` is `param.field`, `param[i]`, or a nested chain rooted at `param`.
    pub(in crate::analyzer) fn expr_is_field_or_index_rooted_at_param(
        param_name: &str,
        expr: &Expression,
    ) -> bool {
        match expr {
            Expression::FieldAccess { object, .. } | Expression::Index { object, .. } => {
                matches!(**object, Expression::Identifier { ref name, .. } if name == param_name)
                    || Self::expr_is_field_or_index_rooted_at_param(param_name, object)
            }
            _ => false,
        }
    }

    pub(crate) fn extract_function_name(&self, expr: &Expression) -> Option<String> {
        match expr {
            Expression::Identifier { name, .. } => Some(name.clone()),
            Expression::FieldAccess { object, field, .. } => {
                if let Some(prefix) = self.extract_function_name(object) {
                    Some(format!("{}::{}", prefix, field))
                } else {
                    Some(field.clone())
                }
            }
            _ => None,
        }
    }

    /// True when `param` is only passed as the key to HashMap-style lookup methods.
    pub(crate) fn is_only_hashmap_lookup_key_param(
        &self,
        param_name: &str,
        body: &[&'ast Statement<'ast>],
        func: &FunctionDecl<'ast>,
    ) -> bool {
        let mut lookups = Vec::new();
        self.collect_hashmap_lookup_key_uses(param_name, body, func, &mut lookups);
        if lookups.is_empty() {
            return false;
        }
        let mut other_uses = false;
        self.collect_non_lookup_param_uses(param_name, body, func, &mut other_uses);
        !other_uses
    }

    /// True when `param` is only read via field/index chains (e.g. `key.bytes == …`),
    /// never as a bare value, method receiver, or call argument.
    pub(crate) fn is_field_access_only_param_usage(
        &self,
        param_name: &str,
        body: &[&'ast Statement<'ast>],
    ) -> bool {
        let mut any_use = false;
        let mut bad_use = false;
        for stmt in body {
            self.check_field_only_param_use_stmt(
                param_name,
                stmt,
                false,
                &mut any_use,
                &mut bad_use,
            );
            if bad_use {
                return false;
            }
        }
        any_use && !bad_use
    }

    /// True when a `let` binding moves a field/index off `param` (`let bytes = key.bytes`).
    pub(crate) fn param_has_field_or_index_move_binding(
        &self,
        param_name: &str,
        body: &[&'ast Statement<'ast>],
    ) -> bool {
        body.iter()
            .any(|stmt| self.stmt_has_field_or_index_move_binding(param_name, stmt))
    }

    /// True when a non-Copy `param.field` is passed as a call/method argument
    // (`return_f64(buf.scores)`). That is a partial move — keep the param Owned.
    pub(crate) fn param_projects_non_copy_field_into_call_arg(
        &self,
        param_name: &str,
        param_type: &Type,
        body: &[&'ast Statement<'ast>],
    ) -> bool {
        body.iter().any(|stmt| {
            self.stmt_projects_non_copy_field_into_call_arg(param_name, param_type, stmt)
        })
    }

    /// P3.570: every `param.field` projection into a call targets a Borrowed/MutBorrowed
    /// formal (`lookup_note(&notes, id)`), so the parent param need not stay Owned.
    pub(crate) fn param_field_projections_only_into_borrowed_formals(
        &self,
        param_name: &str,
        param_type: &Type,
        body: &[&'ast Statement<'ast>],
        registry: &SignatureRegistry,
    ) -> bool {
        let mut saw_projection = false;
        let mut all_borrowed = true;
        self.collect_param_field_projection_formal_modes(
            param_name,
            param_type,
            body,
            registry,
            &mut saw_projection,
            &mut all_borrowed,
        );
        saw_projection && all_borrowed
    }

    fn stmt_projects_non_copy_field_into_call_arg(
        &self,
        param_name: &str,
        param_type: &Type,
        stmt: &Statement,
    ) -> bool {
        match stmt {
            Statement::Let { value, .. }
            | Statement::Assignment { value, .. }
            | Statement::Expression { expr: value, .. }
            | Statement::Return {
                value: Some(value), ..
            } => self.expr_projects_non_copy_field_into_call_arg(param_name, param_type, value),
            Statement::If {
                condition,
                then_block,
                else_block,
                ..
            } => {
                self.expr_projects_non_copy_field_into_call_arg(param_name, param_type, condition)
                    || then_block.iter().any(|s| {
                        self.stmt_projects_non_copy_field_into_call_arg(param_name, param_type, s)
                    })
                    || else_block.as_ref().is_some_and(|b| {
                        b.iter().any(|s| {
                            self.stmt_projects_non_copy_field_into_call_arg(
                                param_name, param_type, s,
                            )
                        })
                    })
            }
            Statement::While {
                condition, body, ..
            } => {
                self.expr_projects_non_copy_field_into_call_arg(param_name, param_type, condition)
                    || body.iter().any(|s| {
                        self.stmt_projects_non_copy_field_into_call_arg(param_name, param_type, s)
                    })
            }
            Statement::For { iterable, body, .. } => {
                self.expr_projects_non_copy_field_into_call_arg(param_name, param_type, iterable)
                    || body.iter().any(|s| {
                        self.stmt_projects_non_copy_field_into_call_arg(param_name, param_type, s)
                    })
            }
            Statement::Match { value, arms, .. } => {
                self.expr_projects_non_copy_field_into_call_arg(param_name, param_type, value)
                    || arms.iter().any(|arm| {
                        arm.guard.is_some_and(|g| {
                            self.expr_projects_non_copy_field_into_call_arg(
                                param_name, param_type, g,
                            )
                        }) || self.expr_projects_non_copy_field_into_call_arg(
                            param_name, param_type, arm.body,
                        )
                    })
            }
            _ => false,
        }
    }

    fn expr_projects_non_copy_field_into_call_arg(
        &self,
        param_name: &str,
        param_type: &Type,
        expr: &Expression,
    ) -> bool {
        match expr {
            Expression::Call { arguments, .. } | Expression::MethodCall { arguments, .. } => {
                arguments.iter().any(|(_, arg)| {
                    self.expr_is_non_copy_field_projection_from_param(param_name, param_type, arg)
                        || self
                            .expr_projects_non_copy_field_into_call_arg(param_name, param_type, arg)
                })
            }
            Expression::FieldAccess { object, .. }
            | Expression::Index { object, .. }
            | Expression::Unary {
                operand: object, ..
            }
            | Expression::TryOp { expr: object, .. } => {
                self.expr_projects_non_copy_field_into_call_arg(param_name, param_type, object)
            }
            Expression::Binary { left, right, .. } => {
                self.expr_projects_non_copy_field_into_call_arg(param_name, param_type, left)
                    || self
                        .expr_projects_non_copy_field_into_call_arg(param_name, param_type, right)
            }
            Expression::Tuple { elements, .. } => elements.iter().any(|e| {
                self.expr_projects_non_copy_field_into_call_arg(param_name, param_type, e)
            }),
            Expression::StructLiteral { fields, .. } => fields.iter().any(|(_, v)| {
                self.expr_is_non_copy_field_projection_from_param(param_name, param_type, v)
                    || self.expr_projects_non_copy_field_into_call_arg(param_name, param_type, v)
            }),
            Expression::Block { statements, .. } => statements.iter().any(|s| {
                self.stmt_projects_non_copy_field_into_call_arg(param_name, param_type, s)
            }),
            _ => false,
        }
    }

    pub(super) fn expr_is_non_copy_field_projection_from_param(
        &self,
        param_name: &str,
        param_type: &Type,
        expr: &Expression,
    ) -> bool {
        let Expression::FieldAccess { object, field, .. } = expr else {
            return false;
        };
        if !matches!(&**object, Expression::Identifier { name, .. } if name == param_name) {
            // Nested `param.a.b` — treat as projection if the root is the param and
            // the final field type is non-Copy.
            let Some(root) = Self::root_identifier_name(expr) else {
                return false;
            };
            if root != param_name {
                return false;
            }
            return self
                .resolve_field_chain_type_from_param(param_type, expr)
                .is_some_and(|ty| !self.is_copy_type(&ty));
        }
        let type_name = match param_type {
            Type::Custom(n) => n.as_str(),
            Type::Reference(inner) | Type::MutableReference(inner) => match &**inner {
                Type::Custom(n) => n.as_str(),
                _ => return !self.is_copy_type(param_type),
            },
            _ => return false,
        };
        let Some(fields) = self.lookup_struct_fields_for_type(type_name) else {
            // Unknown struct layout — be conservative: non-Copy custom params projecting
            // fields into calls keep Owned (safe; shared formals still auto-ref).
            return !self.is_copy_type(param_type);
        };
        fields
            .get(field.as_str())
            .is_some_and(|ft| !self.is_copy_type(ft))
    }

    fn stmt_has_field_or_index_move_binding(&self, param_name: &str, stmt: &Statement) -> bool {
        match stmt {
            Statement::Let { value, .. } => Self::expr_is_field_move_from_param(param_name, value),
            // P3.582/583: bare return/expression field moves + call-arg field moves.
            Statement::Return {
                value: Some(expr), ..
            }
            | Statement::Expression { expr, .. } => {
                Self::expr_is_field_move_from_param(param_name, expr)
            }
            Statement::If {
                then_block,
                else_block,
                ..
            } => {
                then_block
                    .iter()
                    .any(|s| self.stmt_has_field_or_index_move_binding(param_name, s))
                    || else_block.as_ref().is_some_and(|b| {
                        b.iter()
                            .any(|s| self.stmt_has_field_or_index_move_binding(param_name, s))
                    })
            }
            Statement::While { body, .. }
            | Statement::For { body, .. }
            | Statement::Loop { body, .. } => body
                .iter()
                .any(|s| self.stmt_has_field_or_index_move_binding(param_name, s)),
            Statement::Match { arms, .. } => arms
                .iter()
                .any(|arm| Self::expr_is_field_move_from_param(param_name, arm.body)),
            _ => false,
        }
    }
}
