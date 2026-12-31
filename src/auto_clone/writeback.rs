//! Detection of a moved binding being written back.

use super::AutoCloneAnalysis;
use crate::parser::*;
use std::collections::HashSet;

impl AutoCloneAnalysis {
    /// True when `field_path` is moved and later written back (extract or call-arg).
    ///
    /// Patterns:
    /// - `let mut x = self.field; …; self.field = x`
    /// - `let r = f(self.field); …; self.field = r.subfield`
    // - `map = f(map, …)` (direct binding writeback)
    pub fn self_field_has_writeback(
        statements: &[&Statement],
        field_path: &str,
        _move_stmt_idx: usize,
    ) -> bool {
        Self::find_writeback_in_stmts(statements, field_path)
    }

    /// Statement indices where ownership is restored after a move of `binding`.
    ///
    /// Patterns (same global counter scheme as [`build_usage_map`]):
    // - `binding = f(binding, …)`
    // - `let t = f(binding, …); …; binding = t.i` (tuple writeback)
    /// - `let (binding, …) = f(binding, …)` / `let binding = f(binding, …)` (same-stmt restore)
    pub(super) fn collect_direct_writeback_indices(
        statements: &[&Statement],
        binding: &str,
    ) -> HashSet<usize> {
        let mut out = HashSet::new();
        let mut counter: usize = 0;
        Self::collect_direct_writeback_indices_in_stmts(
            statements,
            binding,
            &mut counter,
            &mut out,
        );
        out
    }

    /// True when `stmt_idx` moves `binding` into a call and restores it in the same statement
    /// (direct assign, same-name let, or tuple-slot rebind). Used by codegen multi-use guards.
    pub fn stmt_restores_binding_after_move(
        statements: &[&Statement],
        binding: &str,
        stmt_idx: usize,
    ) -> bool {
        Self::collect_direct_writeback_indices(statements, binding).contains(&stmt_idx)
    }

    fn pattern_binds_identifier(pattern: &Pattern, name: &str) -> bool {
        match pattern {
            Pattern::Identifier(n)
            | Pattern::MutBinding(n)
            | Pattern::Ref(n)
            | Pattern::RefMut(n) => n == name,
            Pattern::Tuple(patterns) | Pattern::Or(patterns) => patterns
                .iter()
                .any(|p| Self::pattern_binds_identifier(p, name)),
            Pattern::Reference(inner) => Self::pattern_binds_identifier(inner, name),
            Pattern::EnumVariant(_, binding) => match binding {
                crate::parser::EnumPatternBinding::None
                | crate::parser::EnumPatternBinding::Wildcard => false,
                crate::parser::EnumPatternBinding::Single(n) => n == name,
                crate::parser::EnumPatternBinding::Tuple(patterns) => patterns
                    .iter()
                    .any(|p| Self::pattern_binds_identifier(p, name)),
                crate::parser::EnumPatternBinding::Struct(fields, _) => fields
                    .iter()
                    .any(|(_, p)| Self::pattern_binds_identifier(p, name)),
            },
            Pattern::Wildcard | Pattern::Literal(_) | Pattern::Range { .. } => false,
        }
    }

    fn collect_direct_writeback_indices_in_stmts(
        statements: &[&Statement],
        binding: &str,
        counter: &mut usize,
        out: &mut HashSet<usize>,
    ) {
        for (i, stmt) in statements.iter().enumerate() {
            let idx = *counter;
            *counter += 1;

            if Self::stmt_is_direct_binding_writeback(stmt, binding) {
                out.insert(idx);
            }

            // Same-stmt ownership restore: `let binding = f(binding, …)` or
            // `let (binding, …) = f(binding, …)` — move then rebind (Row chain).
            if let Statement::Let { pattern, value, .. } = stmt {
                if Self::pattern_binds_identifier(pattern, binding)
                    && Self::expr_call_or_method_has_field_arg(value, binding)
                {
                    out.insert(idx);
                }
            }

            // `let t = f(binding, …); …; binding = t.0` — mark the Let (move site).
            if let Statement::Let {
                pattern: Pattern::Identifier(tmp),
                value,
                ..
            } = stmt
            {
                if tmp != binding && Self::expr_call_or_method_has_field_arg(value, binding) {
                    let restored = statements[i + 1..].iter().any(|later| {
                        Self::stmt_assigns_binding_or_prefix_to_field_path(later, tmp, binding)
                    });
                    if restored {
                        out.insert(idx);
                    }
                }
            }

            match stmt {
                Statement::Let { value, .. } => {
                    // Match `collect_usages_from_statement`: nested Block stmts advance
                    // the shared counter (let-match-as-expression).
                    if let Expression::Block { statements, .. } = value {
                        Self::collect_direct_writeback_indices_in_stmts(
                            statements.as_slice(),
                            binding,
                            counter,
                            out,
                        );
                    }
                }
                Statement::If {
                    then_block,
                    else_block,
                    ..
                } => {
                    Self::collect_direct_writeback_indices_in_stmts(
                        then_block.as_slice(),
                        binding,
                        counter,
                        out,
                    );
                    if let Some(eb) = else_block {
                        Self::collect_direct_writeback_indices_in_stmts(
                            eb.as_slice(),
                            binding,
                            counter,
                            out,
                        );
                    }
                }
                Statement::While { body, .. }
                | Statement::For { body, .. }
                | Statement::Loop { body, .. } => {
                    Self::collect_direct_writeback_indices_in_stmts(
                        body.as_slice(),
                        binding,
                        counter,
                        out,
                    );
                }
                Statement::Match { arms, .. } => {
                    for arm in arms {
                        if let Expression::Block { statements, .. } = arm.body {
                            Self::collect_direct_writeback_indices_in_stmts(
                                statements.as_slice(),
                                binding,
                                counter,
                                out,
                            );
                        }
                    }
                }
                _ => {}
            }
        }
    }

    /// `map = f(map, …)` or `map = map.method(…)` — move into call, assign result back.
    fn stmt_is_direct_binding_writeback(stmt: &Statement, binding: &str) -> bool {
        match stmt {
            Statement::Assignment {
                target,
                value,
                compound_op: None,
                ..
            } => {
                Self::expr_is_field_path(target, binding)
                    && Self::expr_call_or_method_has_field_arg(value, binding)
            }
            _ => false,
        }
    }

    fn find_writeback_in_stmts(statements: &[&Statement], field_path: &str) -> bool {
        for (i, stmt) in statements.iter().enumerate() {
            if Self::stmt_is_direct_binding_writeback(stmt, field_path) {
                return true;
            }
            if let Statement::Let {
                pattern: Pattern::Identifier(binding),
                value,
                ..
            } = stmt
            {
                let extracts_field = Self::expr_is_field_path(value, field_path);
                let call_moves_field = Self::expr_call_or_method_has_field_arg(value, field_path);
                if extracts_field || call_moves_field {
                    for later in statements.iter().skip(i + 1) {
                        if Self::stmt_assigns_binding_or_prefix_to_field_path(
                            later, binding, field_path,
                        ) {
                            return true;
                        }
                    }
                }
            }
            match stmt {
                Statement::If {
                    then_block,
                    else_block,
                    ..
                } => {
                    if Self::find_writeback_in_stmts(then_block, field_path) {
                        return true;
                    }
                    if let Some(eb) = else_block {
                        if Self::find_writeback_in_stmts(eb, field_path) {
                            return true;
                        }
                    }
                }
                Statement::While { body, .. }
                | Statement::For { body, .. }
                | Statement::Loop { body, .. }
                    if Self::find_writeback_in_stmts(body, field_path) =>
                {
                    return true;
                }
                _ => {}
            }
        }
        false
    }

    fn expr_is_field_path(expr: &Expression, field_path: &str) -> bool {
        Self::field_access_path(expr).as_deref() == Some(field_path)
    }

    /// True when `expr` is a call/method-call that passes `field_path` as an owned argument.
    fn expr_call_or_method_has_field_arg(expr: &Expression, field_path: &str) -> bool {
        match expr {
            Expression::Call { arguments, .. } | Expression::MethodCall { arguments, .. } => {
                arguments
                    .iter()
                    .any(|(_, arg)| Self::expr_is_field_path(arg, field_path))
            }
            _ => false,
        }
    }

    fn field_access_path(expr: &Expression) -> Option<String> {
        match expr {
            Expression::FieldAccess { object, field, .. } => {
                let obj = Self::field_access_path(object)?;
                Some(format!("{obj}.{field}"))
            }
            Expression::Identifier { name, .. } => Some(name.clone()),
            _ => None,
        }
    }

    /// True when `expr` is `binding` or `binding.field…` (writeback from call result).
    fn expr_is_binding_or_field_of(expr: &Expression, binding: &str) -> bool {
        match Self::field_access_path(expr) {
            Some(path) => path == binding || path.starts_with(&format!("{binding}.")),
            None => false,
        }
    }

    fn stmt_assigns_binding_or_prefix_to_field_path(
        stmt: &Statement,
        binding: &str,
        field_path: &str,
    ) -> bool {
        match stmt {
            Statement::Assignment {
                target,
                value,
                compound_op: None,
                ..
            } => {
                Self::expr_is_field_path(target, field_path)
                    && Self::expr_is_binding_or_field_of(value, binding)
            }
            Statement::If {
                then_block,
                else_block,
                ..
            } => {
                then_block.iter().any(|s| {
                    Self::stmt_assigns_binding_or_prefix_to_field_path(s, binding, field_path)
                }) || else_block.as_ref().is_some_and(|eb| {
                    eb.iter().any(|s| {
                        Self::stmt_assigns_binding_or_prefix_to_field_path(s, binding, field_path)
                    })
                })
            }
            Statement::While { body, .. }
            | Statement::For { body, .. }
            | Statement::Loop { body, .. } => body.iter().any(|s| {
                Self::stmt_assigns_binding_or_prefix_to_field_path(s, binding, field_path)
            }),
            _ => false,
        }
    }
}
