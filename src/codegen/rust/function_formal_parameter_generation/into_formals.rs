//! Which text formals may be written `impl Into<String>`: those whose every use converts.

use crate::analyzer::task_structure::children;
use crate::codegen::rust::CodeGenerator;
use crate::parser::{Expression, Statement};
use crate::type_classification::is_language_level_payload_method;

impl<'ast> CodeGenerator<'ast> {
    /// Is every use of the text formal `param` in `body` one that the generator converts?
    ///
    /// An `impl Into<String>` formal is not text until `.into()` is written, and `.into()` turns it
    /// into the text it stands for in three places: a struct literal's field that is declared text,
    /// an assignment to a field, and an argument of a method. Anywhere else (a list or tuple
    /// element, the payload of an enum variant, a map key, `+`, a macro argument) the value itself
    /// is used, so the formal has to be `String`.
    pub(super) fn every_use_converts_into_text(
        &self,
        body: &[&Statement<'_>],
        param: &str,
    ) -> bool {
        body.iter().all(|s| self.stmt_uses_convert(s, param))
    }

    fn stmt_uses_convert(&self, stmt: &Statement<'_>, param: &str) -> bool {
        let expr = |e: &Expression<'_>| self.expr_uses_convert(e, param);
        let block = |b: &[&Statement<'_>]| self.every_use_converts_into_text(b, param);
        match stmt {
            Statement::Assignment { target, value, .. } => {
                let stored =
                    is_param(value, param) && matches!(target, Expression::FieldAccess { .. });
                expr(target) && (stored || expr(value))
            }
            Statement::Let {
                value, else_block, ..
            } => expr(value) && else_block.as_deref().is_none_or(block),
            Statement::Const { value, .. }
            | Statement::Static { value, .. }
            | Statement::Expression { expr: value, .. } => expr(value),
            Statement::Return { value, .. } | Statement::Break { value, .. } => {
                value.is_none_or(expr)
            }
            Statement::If {
                condition,
                then_block,
                else_block,
                ..
            } => expr(condition) && block(then_block) && else_block.as_deref().is_none_or(block),
            Statement::Match { value, arms, .. } => {
                expr(value)
                    && arms
                        .iter()
                        .all(|a| a.guard.is_none_or(expr) && expr(a.body))
            }
            Statement::For {
                iterable: head,
                body,
                ..
            }
            | Statement::While {
                condition: head,
                body,
                ..
            } => expr(head) && block(body),
            Statement::Loop { body, .. } => block(body),
            Statement::Defer { statement, .. } => self.stmt_uses_convert(statement, param),
            Statement::Continue { .. } | Statement::Use { .. } => true,
        }
    }

    fn expr_uses_convert(&self, expr: &Expression<'_>, param: &str) -> bool {
        let converts = |e: &Expression<'_>| self.expr_uses_convert(e, param);
        match expr {
            Expression::Identifier { name, .. } => name != param,
            Expression::Block { statements, .. } => {
                self.every_use_converts_into_text(statements, param)
            }
            Expression::StructLiteral { name, fields, .. } => {
                fields.iter().all(|(field, value)| {
                    if is_param(value, param) {
                        self.text_field_converts(name, field, param)
                    } else {
                        converts(value)
                    }
                })
            }
            Expression::MethodCall {
                object,
                method,
                arguments,
                ..
            } => {
                let payload = is_language_level_payload_method(method);
                converts(object)
                    && arguments
                        .iter()
                        .all(|(_, a)| (!payload && is_param(a, param)) || converts(a))
            }
            _ => children(expr).into_iter().all(converts),
        }
    }

    /// Does a struct literal write `.into()` for `field: param`? It does for a field that is
    /// declared text, and for the shorthand spelling where the declaration is not known.
    fn text_field_converts(&self, struct_name: &str, field: &str, param: &str) -> bool {
        match self
            .lookup_struct_field_types(struct_name)
            .and_then(|fields| fields.get(field))
        {
            Some(ty) => crate::codegen::rust::string_utilities::param_is_owned_string_type(ty),
            None => field == param,
        }
    }
}

fn is_param(expr: &Expression<'_>, param: &str) -> bool {
    matches!(expr, Expression::Identifier { name, .. } if name == param)
}
