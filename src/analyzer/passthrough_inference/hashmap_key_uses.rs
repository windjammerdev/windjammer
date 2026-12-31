//! Hash-map lookup-key uses of a parameter versus all other uses.

use crate::analyzer::{Analyzer, SignatureRegistry};
use crate::parser::*;

impl<'ast> Analyzer<'ast> {
    pub(super) fn collect_hashmap_lookup_key_uses(
        &self,
        param_name: &str,
        body: &[&'ast Statement<'ast>],
        func: &FunctionDecl<'ast>,
        results: &mut Vec<()>,
    ) {
        for stmt in body {
            self.collect_hashmap_lookup_key_uses_stmt(param_name, stmt, func, results);
        }
    }

    fn collect_hashmap_lookup_key_uses_stmt(
        &self,
        param_name: &str,
        stmt: &Statement,
        func: &FunctionDecl<'ast>,
        results: &mut Vec<()>,
    ) {
        match stmt {
            Statement::Expression { expr, .. }
            | Statement::Let { value: expr, .. }
            | Statement::Return {
                value: Some(expr), ..
            } => {
                self.collect_hashmap_lookup_key_uses_expr(param_name, expr, func, results);
            }
            Statement::If {
                condition,
                then_block,
                else_block,
                ..
            } => {
                self.collect_hashmap_lookup_key_uses_expr(param_name, condition, func, results);
                for s in then_block {
                    self.collect_hashmap_lookup_key_uses_stmt(param_name, s, func, results);
                }
                if let Some(else_block) = else_block {
                    for s in else_block {
                        self.collect_hashmap_lookup_key_uses_stmt(param_name, s, func, results);
                    }
                }
            }
            Statement::While {
                condition, body, ..
            } => {
                self.collect_hashmap_lookup_key_uses_expr(param_name, condition, func, results);
                for s in body {
                    self.collect_hashmap_lookup_key_uses_stmt(param_name, s, func, results);
                }
            }
            Statement::For { iterable, body, .. } => {
                self.collect_hashmap_lookup_key_uses_expr(param_name, iterable, func, results);
                for s in body {
                    self.collect_hashmap_lookup_key_uses_stmt(param_name, s, func, results);
                }
            }
            Statement::Match { value, arms, .. } => {
                self.collect_hashmap_lookup_key_uses_expr(param_name, value, func, results);
                for arm in arms {
                    if let Some(guard) = arm.guard {
                        self.collect_hashmap_lookup_key_uses_expr(param_name, guard, func, results);
                    }
                    self.collect_hashmap_lookup_key_uses_expr(param_name, arm.body, func, results);
                }
            }
            _ => {}
        }
    }

    fn collect_hashmap_lookup_key_uses_expr(
        &self,
        param_name: &str,
        expr: &Expression,
        func: &FunctionDecl<'ast>,
        results: &mut Vec<()>,
    ) {
        if let Some((object, method, arguments)) =
            super::stdlib_method_traits::decompose_collection_key_lookup(expr)
        {
            if self.is_validated_collection_key_lookup(object, method, arguments, param_name, func)
            {
                results.push(());
            }
            self.collect_hashmap_lookup_key_uses_expr(param_name, object, func, results);
            for (_, arg) in arguments {
                self.collect_hashmap_lookup_key_uses_expr(param_name, arg, func, results);
            }
            return;
        }
        match expr {
            Expression::MethodCall {
                object, arguments, ..
            } => {
                self.collect_hashmap_lookup_key_uses_expr(param_name, object, func, results);
                for (_, arg) in arguments {
                    self.collect_hashmap_lookup_key_uses_expr(param_name, arg, func, results);
                }
            }
            Expression::Call {
                function,
                arguments,
                ..
            } => {
                self.collect_hashmap_lookup_key_uses_expr(param_name, function, func, results);
                for (_, arg) in arguments {
                    self.collect_hashmap_lookup_key_uses_expr(param_name, arg, func, results);
                }
            }
            Expression::FieldAccess { object, .. }
            | Expression::Unary {
                operand: object, ..
            }
            | Expression::TryOp { expr: object, .. } => {
                self.collect_hashmap_lookup_key_uses_expr(param_name, object, func, results);
            }
            Expression::Binary { left, right, .. } => {
                self.collect_hashmap_lookup_key_uses_expr(param_name, left, func, results);
                self.collect_hashmap_lookup_key_uses_expr(param_name, right, func, results);
            }
            Expression::Block { statements, .. } => {
                for stmt in statements {
                    self.collect_hashmap_lookup_key_uses_stmt(param_name, stmt, func, results);
                }
            }
            _ => {}
        }
    }

    fn is_validated_collection_key_lookup(
        &self,
        object: &Expression,
        method: &str,
        arguments: &[(Option<String>, &Expression)],
        param_name: &str,
        func: &FunctionDecl<'ast>,
    ) -> bool {
        arguments
            .first()
            .is_some_and(|(_, arg)| self.expr_is_identifier(arg, param_name))
            && super::stdlib_method_traits::is_collection_key_arg_on_receiver(
                method,
                0,
                self.receiver_type_name_from_expr(object, func).as_deref(),
                SignatureRegistry::stdlib(),
            )
    }

    pub(super) fn collect_non_lookup_param_uses(
        &self,
        param_name: &str,
        body: &[&'ast Statement<'ast>],
        func: &FunctionDecl<'ast>,
        found: &mut bool,
    ) {
        if *found {
            return;
        }
        for stmt in body {
            self.collect_non_lookup_param_uses_stmt(param_name, stmt, func, found);
        }
    }

    fn collect_non_lookup_param_uses_stmt(
        &self,
        param_name: &str,
        stmt: &Statement,
        func: &FunctionDecl<'ast>,
        found: &mut bool,
    ) {
        if *found {
            return;
        }
        match stmt {
            Statement::Expression { expr, .. }
            | Statement::Let { value: expr, .. }
            | Statement::Return {
                value: Some(expr), ..
            } => {
                self.collect_non_lookup_param_uses_expr(param_name, expr, func, found);
            }
            Statement::If {
                condition,
                then_block,
                else_block,
                ..
            } => {
                self.collect_non_lookup_param_uses_expr(param_name, condition, func, found);
                for s in then_block {
                    self.collect_non_lookup_param_uses_stmt(param_name, s, func, found);
                }
                if let Some(else_block) = else_block {
                    for s in else_block {
                        self.collect_non_lookup_param_uses_stmt(param_name, s, func, found);
                    }
                }
            }
            Statement::Match { value, arms, .. } => {
                self.collect_non_lookup_param_uses_expr(param_name, value, func, found);
                for arm in arms {
                    if let Some(guard) = arm.guard {
                        self.collect_non_lookup_param_uses_expr(param_name, guard, func, found);
                    }
                    self.collect_non_lookup_param_uses_expr(param_name, arm.body, func, found);
                }
            }
            Statement::While {
                condition, body, ..
            } => {
                self.collect_non_lookup_param_uses_expr(param_name, condition, func, found);
                for s in body {
                    self.collect_non_lookup_param_uses_stmt(param_name, s, func, found);
                }
            }
            Statement::For { iterable, body, .. } => {
                self.collect_non_lookup_param_uses_expr(param_name, iterable, func, found);
                for s in body {
                    self.collect_non_lookup_param_uses_stmt(param_name, s, func, found);
                }
            }
            _ => {}
        }
    }

    fn collect_non_lookup_param_uses_expr(
        &self,
        param_name: &str,
        expr: &Expression,
        func: &FunctionDecl<'ast>,
        found: &mut bool,
    ) {
        if *found {
            return;
        }
        match expr {
            Expression::Identifier { name, .. } if name == param_name => {
                *found = true;
            }
            _ if super::stdlib_method_traits::decompose_collection_key_lookup(expr)
                .is_some_and(|(object, method, args)| {
                    self.is_validated_collection_key_lookup(object, method, args, param_name, func)
                }) =>
            {
                if let Some((object, _method, arguments)) =
                    super::stdlib_method_traits::decompose_collection_key_lookup(expr)
                {
                    self.collect_non_lookup_param_uses_expr(param_name, object, func, found);
                    for (i, (_, arg)) in arguments.iter().enumerate() {
                        if i == 0 {
                            continue;
                        }
                        self.collect_non_lookup_param_uses_expr(param_name, arg, func, found);
                    }
                }
            }
            Expression::MethodCall {
                object,
                method,
                arguments,
                ..
            } => {
                let is_lookup = self.is_validated_collection_key_lookup(
                    object,
                    method,
                    arguments.as_slice(),
                    param_name,
                    func,
                );
                if !is_lookup {
                    for (_, arg) in arguments {
                        if self.expr_is_identifier(arg, param_name) {
                            *found = true;
                            return;
                        }
                    }
                }
                self.collect_non_lookup_param_uses_expr(param_name, object, func, found);
                for (i, (_, arg)) in arguments.iter().enumerate() {
                    // Map/set lookup keys are reads — do not count the key argument as a
                    // separate non-lookup use (fixes `match map.get(id)` / `set.contains(id)`).
                    if is_lookup && i == 0 {
                        continue;
                    }
                    self.collect_non_lookup_param_uses_expr(param_name, arg, func, found);
                }
            }
            Expression::Call {
                function,
                arguments,
                ..
            } => {
                for (_, arg) in arguments {
                    if self.expr_is_identifier(arg, param_name) {
                        *found = true;
                        return;
                    }
                }
                self.collect_non_lookup_param_uses_expr(param_name, function, func, found);
                for (_, arg) in arguments {
                    self.collect_non_lookup_param_uses_expr(param_name, arg, func, found);
                }
            }
            Expression::FieldAccess { object, .. }
            | Expression::Unary {
                operand: object, ..
            }
            | Expression::TryOp { expr: object, .. } => {
                self.collect_non_lookup_param_uses_expr(param_name, object, func, found);
            }
            Expression::Binary { left, right, .. } => {
                self.collect_non_lookup_param_uses_expr(param_name, left, func, found);
                self.collect_non_lookup_param_uses_expr(param_name, right, func, found);
            }
            Expression::Block { statements, .. } => {
                for stmt in statements {
                    self.collect_non_lookup_param_uses_stmt(param_name, stmt, func, found);
                }
            }
            _ => {}
        }
    }
}
