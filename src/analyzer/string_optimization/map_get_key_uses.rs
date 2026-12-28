//! Parameters used only as map lookup keys.

use crate::analyzer::Analyzer;
use crate::parser::{Expression, FunctionDecl, Statement, Type};

impl<'ast> Analyzer<'ast> {
    /// Params whose only direct use is a map/set key lookup keep owned `String` formals.
    fn param_only_used_as_map_get_key(
        &self,
        param_name: &str,
        body: &[&Statement],
        func: &FunctionDecl,
    ) -> bool {
        let mut key_uses = 0usize;
        let mut other_uses = 0usize;
        self.collect_map_get_key_uses(body, param_name, func, &mut key_uses, &mut other_uses);
        key_uses > 0 && other_uses == 0
    }

    /// dogfood route helpers: owned `String` keys for qualified `std::collections::HashMap` lookups.
    pub(super) fn param_only_used_as_qualified_map_get_key(
        &self,
        param_name: &str,
        body: &[&Statement],
        func: &FunctionDecl,
    ) -> bool {
        let mut key_uses = 0usize;
        let mut other_uses = 0usize;
        self.collect_qualified_map_get_key_uses(
            body,
            param_name,
            func,
            &mut key_uses,
            &mut other_uses,
        );
        key_uses > 0 && other_uses == 0
    }

    fn collect_qualified_map_get_key_uses(
        &self,
        body: &[&Statement],
        param_name: &str,
        func: &FunctionDecl,
        key_uses: &mut usize,
        other_uses: &mut usize,
    ) {
        for stmt in body {
            self.statement_collect_qualified_map_get_key_uses(
                stmt, param_name, func, key_uses, other_uses,
            );
        }
    }

    fn statement_collect_qualified_map_get_key_uses(
        &self,
        stmt: &Statement,
        param_name: &str,
        func: &FunctionDecl,
        key_uses: &mut usize,
        other_uses: &mut usize,
    ) {
        match stmt {
            Statement::Expression { expr, .. } => {
                self.expression_collect_qualified_map_get_key_uses(
                    expr, param_name, func, key_uses, other_uses,
                );
            }
            Statement::Let {
                value, else_block, ..
            } => {
                self.expression_collect_qualified_map_get_key_uses(
                    value, param_name, func, key_uses, other_uses,
                );
                if let Some(b) = else_block {
                    self.collect_qualified_map_get_key_uses(
                        b, param_name, func, key_uses, other_uses,
                    );
                }
            }
            Statement::Return {
                value: Some(expr), ..
            } => {
                self.expression_collect_qualified_map_get_key_uses(
                    expr, param_name, func, key_uses, other_uses,
                );
            }
            Statement::If {
                then_block,
                else_block,
                condition,
                ..
            } => {
                self.expression_collect_qualified_map_get_key_uses(
                    condition, param_name, func, key_uses, other_uses,
                );
                self.collect_qualified_map_get_key_uses(
                    then_block, param_name, func, key_uses, other_uses,
                );
                if let Some(b) = else_block {
                    self.collect_qualified_map_get_key_uses(
                        b, param_name, func, key_uses, other_uses,
                    );
                }
            }
            Statement::Match { value, arms, .. } => {
                self.expression_collect_qualified_map_get_key_uses(
                    value, param_name, func, key_uses, other_uses,
                );
                for arm in arms {
                    self.expression_collect_qualified_map_get_key_uses(
                        arm.body, param_name, func, key_uses, other_uses,
                    );
                }
            }
            Statement::While {
                body, condition, ..
            } => {
                self.expression_collect_qualified_map_get_key_uses(
                    condition, param_name, func, key_uses, other_uses,
                );
                self.collect_qualified_map_get_key_uses(
                    body, param_name, func, key_uses, other_uses,
                );
            }
            Statement::For { body, iterable, .. } => {
                self.expression_collect_qualified_map_get_key_uses(
                    iterable, param_name, func, key_uses, other_uses,
                );
                self.collect_qualified_map_get_key_uses(
                    body, param_name, func, key_uses, other_uses,
                );
            }
            _ => {}
        }
    }

    fn expression_collect_qualified_map_get_key_uses(
        &self,
        expr: &Expression,
        param_name: &str,
        func: &FunctionDecl,
        key_uses: &mut usize,
        other_uses: &mut usize,
    ) {
        if let Some((object, method, arguments)) =
            super::stdlib_method_traits::decompose_collection_key_lookup(expr)
        {
            let receiver_ty = self.receiver_param_type_from_expr(object, func);
            let qualified_receiver =
                receiver_ty.is_some_and(super::stdlib_method_traits::is_qualified_collection_type);
            let receiver_base =
                receiver_ty.and_then(crate::type_classification::type_to_registry_base);
            for (i, (_, arg)) in arguments.iter().enumerate() {
                if self.expr_is_identifier(arg, param_name) {
                    if qualified_receiver
                        && super::stdlib_method_traits::is_collection_key_arg_on_receiver(
                            method,
                            i,
                            receiver_base.as_deref(),
                            super::SignatureRegistry::stdlib(),
                        )
                    {
                        *key_uses += 1;
                    } else {
                        *other_uses += 1;
                    }
                }
            }
            self.expression_collect_qualified_map_get_key_uses(
                object, param_name, func, key_uses, other_uses,
            );
            for (_, arg) in arguments {
                self.expression_collect_qualified_map_get_key_uses(
                    arg, param_name, func, key_uses, other_uses,
                );
            }
            return;
        }
        match expr {
            Expression::MethodCall {
                object,
                method,
                arguments,
                ..
            } => {
                let qualified_receiver = self
                    .receiver_param_type_from_expr(object, func)
                    .is_some_and(super::stdlib_method_traits::is_qualified_collection_type);
                for (i, (_, arg)) in arguments.iter().enumerate() {
                    if self.expr_is_identifier(arg, param_name) {
                        let receiver = self
                            .receiver_param_type_from_expr(object, func)
                            .and_then(crate::type_classification::type_to_registry_base);
                        if qualified_receiver
                            && super::stdlib_method_traits::is_collection_key_arg_on_receiver(
                                method,
                                i,
                                receiver.as_deref(),
                                super::SignatureRegistry::stdlib(),
                            )
                        {
                            *key_uses += 1;
                        } else {
                            *other_uses += 1;
                        }
                    }
                }
                self.expression_collect_qualified_map_get_key_uses(
                    object, param_name, func, key_uses, other_uses,
                );
                for (_, arg) in arguments {
                    self.expression_collect_qualified_map_get_key_uses(
                        arg, param_name, func, key_uses, other_uses,
                    );
                }
            }
            Expression::Call {
                function,
                arguments,
                ..
            } => {
                self.expression_collect_qualified_map_get_key_uses(
                    function, param_name, func, key_uses, other_uses,
                );
                for (_, arg) in arguments {
                    self.expression_collect_qualified_map_get_key_uses(
                        arg, param_name, func, key_uses, other_uses,
                    );
                }
            }
            Expression::Binary { left, right, .. } => {
                self.expression_collect_qualified_map_get_key_uses(
                    left, param_name, func, key_uses, other_uses,
                );
                self.expression_collect_qualified_map_get_key_uses(
                    right, param_name, func, key_uses, other_uses,
                );
            }
            Expression::Unary { operand, .. } => {
                self.expression_collect_qualified_map_get_key_uses(
                    operand, param_name, func, key_uses, other_uses,
                );
            }
            Expression::FieldAccess { object, .. } => {
                self.expression_collect_qualified_map_get_key_uses(
                    object, param_name, func, key_uses, other_uses,
                );
            }
            Expression::Index { object, index, .. } => {
                self.expression_collect_qualified_map_get_key_uses(
                    object, param_name, func, key_uses, other_uses,
                );
                self.expression_collect_qualified_map_get_key_uses(
                    index, param_name, func, key_uses, other_uses,
                );
            }
            Expression::Block { statements, .. } => {
                self.collect_qualified_map_get_key_uses(
                    statements, param_name, func, key_uses, other_uses,
                );
            }
            _ => {}
        }
    }

    pub(crate) fn receiver_param_type_from_expr<'a>(
        &self,
        object: &'a Expression,
        func: &'a FunctionDecl,
    ) -> Option<&'a Type> {
        if let Expression::Identifier { name, .. } = object {
            func.parameters
                .iter()
                .find(|p| p.name == *name)
                .map(|p| &p.type_)
        } else {
            None
        }
    }

    fn collect_map_get_key_uses(
        &self,
        body: &[&Statement],
        param_name: &str,
        func: &FunctionDecl,
        key_uses: &mut usize,
        other_uses: &mut usize,
    ) {
        for stmt in body {
            self.statement_collect_map_get_key_uses(stmt, param_name, func, key_uses, other_uses);
        }
    }

    fn statement_collect_map_get_key_uses(
        &self,
        stmt: &Statement,
        param_name: &str,
        func: &FunctionDecl,
        key_uses: &mut usize,
        other_uses: &mut usize,
    ) {
        match stmt {
            Statement::Expression { expr, .. } => {
                self.expression_collect_map_get_key_uses(
                    expr, param_name, func, key_uses, other_uses,
                );
            }
            Statement::Let {
                value, else_block, ..
            } => {
                self.expression_collect_map_get_key_uses(
                    value, param_name, func, key_uses, other_uses,
                );
                if let Some(b) = else_block {
                    self.collect_map_get_key_uses(b, param_name, func, key_uses, other_uses);
                }
            }
            Statement::Return {
                value: Some(expr), ..
            } => {
                self.expression_collect_map_get_key_uses(
                    expr, param_name, func, key_uses, other_uses,
                );
            }
            Statement::If {
                then_block,
                else_block,
                condition,
                ..
            } => {
                self.expression_collect_map_get_key_uses(
                    condition, param_name, func, key_uses, other_uses,
                );
                self.collect_map_get_key_uses(then_block, param_name, func, key_uses, other_uses);
                if let Some(b) = else_block {
                    self.collect_map_get_key_uses(b, param_name, func, key_uses, other_uses);
                }
            }
            Statement::Match { value, arms, .. } => {
                self.expression_collect_map_get_key_uses(
                    value, param_name, func, key_uses, other_uses,
                );
                for arm in arms {
                    self.expression_collect_map_get_key_uses(
                        arm.body, param_name, func, key_uses, other_uses,
                    );
                }
            }
            Statement::While {
                body, condition, ..
            } => {
                self.expression_collect_map_get_key_uses(
                    condition, param_name, func, key_uses, other_uses,
                );
                self.collect_map_get_key_uses(body, param_name, func, key_uses, other_uses);
            }
            Statement::For { body, iterable, .. } => {
                self.expression_collect_map_get_key_uses(
                    iterable, param_name, func, key_uses, other_uses,
                );
                self.collect_map_get_key_uses(body, param_name, func, key_uses, other_uses);
            }
            _ => {}
        }
    }

    fn expression_collect_map_get_key_uses(
        &self,
        expr: &Expression,
        param_name: &str,
        func: &FunctionDecl,
        key_uses: &mut usize,
        other_uses: &mut usize,
    ) {
        if let Some((object, method, arguments)) =
            super::stdlib_method_traits::decompose_collection_key_lookup(expr)
        {
            for (i, (_, arg)) in arguments.iter().enumerate() {
                if self.expr_is_identifier(arg, param_name) {
                    let receiver = self.receiver_type_name_from_expr(object, func);
                    if super::stdlib_method_traits::is_collection_key_arg_on_receiver(
                        method,
                        i,
                        receiver.as_deref(),
                        super::SignatureRegistry::stdlib(),
                    ) {
                        *key_uses += 1;
                    } else {
                        *other_uses += 1;
                    }
                }
            }
            self.expression_collect_map_get_key_uses(
                object, param_name, func, key_uses, other_uses,
            );
            for (_, arg) in arguments {
                self.expression_collect_map_get_key_uses(
                    arg, param_name, func, key_uses, other_uses,
                );
            }
            return;
        }
        match expr {
            Expression::MethodCall {
                object,
                method,
                arguments,
                ..
            } => {
                for (i, (_, arg)) in arguments.iter().enumerate() {
                    if self.expr_is_identifier(arg, param_name) {
                        let receiver = self.receiver_type_name_from_expr(object, func);
                        if super::stdlib_method_traits::is_collection_key_arg_on_receiver(
                            method,
                            i,
                            receiver.as_deref(),
                            super::SignatureRegistry::stdlib(),
                        ) {
                            *key_uses += 1;
                        } else {
                            *other_uses += 1;
                        }
                    }
                }
                self.expression_collect_map_get_key_uses(
                    object, param_name, func, key_uses, other_uses,
                );
                for (_, arg) in arguments {
                    self.expression_collect_map_get_key_uses(
                        arg, param_name, func, key_uses, other_uses,
                    );
                }
            }
            Expression::Call {
                function,
                arguments,
                ..
            } => {
                self.expression_collect_map_get_key_uses(
                    function, param_name, func, key_uses, other_uses,
                );
                for (_, arg) in arguments {
                    self.expression_collect_map_get_key_uses(
                        arg, param_name, func, key_uses, other_uses,
                    );
                }
            }
            Expression::Binary { left, right, .. } => {
                self.expression_collect_map_get_key_uses(
                    left, param_name, func, key_uses, other_uses,
                );
                self.expression_collect_map_get_key_uses(
                    right, param_name, func, key_uses, other_uses,
                );
            }
            Expression::Unary { operand, .. } => {
                self.expression_collect_map_get_key_uses(
                    operand, param_name, func, key_uses, other_uses,
                );
            }
            Expression::FieldAccess { object, .. } => {
                self.expression_collect_map_get_key_uses(
                    object, param_name, func, key_uses, other_uses,
                );
            }
            Expression::Index { object, index, .. } => {
                self.expression_collect_map_get_key_uses(
                    object, param_name, func, key_uses, other_uses,
                );
                self.expression_collect_map_get_key_uses(
                    index, param_name, func, key_uses, other_uses,
                );
            }
            Expression::Block { statements, .. } => {
                self.collect_map_get_key_uses(statements, param_name, func, key_uses, other_uses);
            }
            _ => {}
        }
    }

    pub(crate) fn receiver_type_name_from_expr(
        &self,
        object: &Expression,
        func: &FunctionDecl,
    ) -> Option<String> {
        self.infer_receiver_type_base(object, func)
    }
}
