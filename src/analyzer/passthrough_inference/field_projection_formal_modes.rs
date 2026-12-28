//! Formal modes for parameter field projections passed into calls.

use crate::analyzer::{Analyzer, SignatureRegistry};
use crate::parser::*;

impl<'ast> Analyzer<'ast> {
    pub(super) fn collect_param_field_projection_formal_modes(
        &self,
        param_name: &str,
        param_type: &Type,
        body: &[&'ast Statement<'ast>],
        registry: &SignatureRegistry,
        saw_projection: &mut bool,
        all_borrowed: &mut bool,
    ) {
        for stmt in body {
            self.stmt_collect_param_field_projection_formal_modes(
                param_name,
                param_type,
                stmt,
                registry,
                saw_projection,
                all_borrowed,
            );
        }
    }

    fn stmt_collect_param_field_projection_formal_modes(
        &self,
        param_name: &str,
        param_type: &Type,
        stmt: &Statement,
        registry: &SignatureRegistry,
        saw_projection: &mut bool,
        all_borrowed: &mut bool,
    ) {
        match stmt {
            Statement::Let { value, .. }
            | Statement::Assignment { value, .. }
            | Statement::Expression { expr: value, .. }
            | Statement::Return {
                value: Some(value), ..
            } => self.expr_collect_param_field_projection_formal_modes(
                param_name,
                param_type,
                value,
                registry,
                saw_projection,
                all_borrowed,
            ),
            Statement::If {
                condition,
                then_block,
                else_block,
                ..
            } => {
                self.expr_collect_param_field_projection_formal_modes(
                    param_name,
                    param_type,
                    condition,
                    registry,
                    saw_projection,
                    all_borrowed,
                );
                for s in then_block {
                    self.stmt_collect_param_field_projection_formal_modes(
                        param_name,
                        param_type,
                        s,
                        registry,
                        saw_projection,
                        all_borrowed,
                    );
                }
                if let Some(b) = else_block {
                    for s in b {
                        self.stmt_collect_param_field_projection_formal_modes(
                            param_name,
                            param_type,
                            s,
                            registry,
                            saw_projection,
                            all_borrowed,
                        );
                    }
                }
            }
            Statement::While {
                condition, body, ..
            } => {
                self.expr_collect_param_field_projection_formal_modes(
                    param_name,
                    param_type,
                    condition,
                    registry,
                    saw_projection,
                    all_borrowed,
                );
                for s in body {
                    self.stmt_collect_param_field_projection_formal_modes(
                        param_name,
                        param_type,
                        s,
                        registry,
                        saw_projection,
                        all_borrowed,
                    );
                }
            }
            Statement::For { iterable, body, .. } => {
                self.expr_collect_param_field_projection_formal_modes(
                    param_name,
                    param_type,
                    iterable,
                    registry,
                    saw_projection,
                    all_borrowed,
                );
                for s in body {
                    self.stmt_collect_param_field_projection_formal_modes(
                        param_name,
                        param_type,
                        s,
                        registry,
                        saw_projection,
                        all_borrowed,
                    );
                }
            }
            Statement::Match { value, arms, .. } => {
                self.expr_collect_param_field_projection_formal_modes(
                    param_name,
                    param_type,
                    value,
                    registry,
                    saw_projection,
                    all_borrowed,
                );
                for arm in arms {
                    if let Some(g) = arm.guard {
                        self.expr_collect_param_field_projection_formal_modes(
                            param_name,
                            param_type,
                            g,
                            registry,
                            saw_projection,
                            all_borrowed,
                        );
                    }
                    self.expr_collect_param_field_projection_formal_modes(
                        param_name,
                        param_type,
                        arm.body,
                        registry,
                        saw_projection,
                        all_borrowed,
                    );
                }
            }
            _ => {}
        }
    }
}
