//! The declared type of a value the walk meets: what the solver read from the declarations, else what the value is
//! built from. `None` where neither says it; such a value is not judged.

use super::walk::Walk;
use crate::intrinsics::Intrinsic;
use crate::parser::ast::core::{Expression, Statement};
use crate::parser::Type;

impl<'a, 'ast> Walk<'a, 'ast> {
    pub(super) fn type_of(&self, e: &Expression<'ast>) -> Option<Type> {
        match e {
            Expression::Identifier { name, .. } => {
                let declared = self.facts.read_type(self.f, e).filter(|t| !has_unknown(t));
                declared
                    .or_else(|| self.local(name)?.type_.clone())
                    .or_else(|| self.facts.solved_type(self.f, name))
            }
            Expression::FieldAccess { object, field, .. } => {
                self.facts.part_type(&self.type_of(object)?, field)
            }
            Expression::Array { elements, .. } => self.list_of(elements),
            Expression::MacroInvocation { name, args, .. }
                if Intrinsic::from_macro_name(name) == Some(Intrinsic::Vec) =>
            {
                self.list_of(args)
            }
            Expression::Tuple { elements, .. } => elements
                .iter()
                .map(|e| self.type_of(e).or(Some(Type::Infer)))
                .collect::<Option<Vec<_>>>()
                .map(Type::Tuple),
            Expression::StructLiteral { name, .. } => Some(Type::Custom(name.clone())),
            Expression::Call {
                function,
                arguments,
                ..
            } => self.type_of_call(function, arguments),
            Expression::MethodCall { object, method, .. } => {
                let receiver = self.type_of(object)?;
                match self.facts.method(self.f, &receiver, method) {
                    Some(callee) => self.facts.return_type(callee),
                    None => self.facts.std_method_returns(&receiver, method),
                }
            }
            Expression::Block { statements, .. } => self.type_of_tail(statements),
            _ => None,
        }
    }

    fn list_of(&self, elements: &[&Expression<'ast>]) -> Option<Type> {
        elements
            .iter()
            .find_map(|e| self.type_of(e))
            .map(|t| Type::Vec(Box::new(t)))
    }

    fn type_of_call(
        &self,
        function: &Expression<'ast>,
        arguments: &[(Option<String>, &Expression<'ast>)],
    ) -> Option<Type> {
        let path = self.function_path(function)?;
        if let Some(callee) = self.facts.callee(self.f, &path) {
            return self.facts.return_type(callee);
        }
        // `Some(v)`, `Ok(v)`: what matters here is that the value holds `v`, which both do alike
        if crate::type_classification::is_option_result_payload_constructor(&path) {
            return self
                .type_of(arguments.first()?.1)
                .map(|t| Type::Option(Box::new(t)));
        }
        self.facts.variant_type(&path)
    }

    fn type_of_tail(&self, body: &[&Statement<'ast>]) -> Option<Type> {
        match body.last()? {
            Statement::Expression { expr, .. } => self.type_of(expr),
            Statement::If {
                then_block,
                else_block,
                ..
            } => self
                .type_of_tail(then_block)
                .or_else(|| self.type_of_tail(else_block.as_deref()?)),
            Statement::Match { arms, .. } => arms.iter().find_map(|a| self.type_of(a.body)),
            _ => None,
        }
    }
}

/// `Vec<_>`: the declarations say what it is, not what it holds.
fn has_unknown(t: &Type) -> bool {
    match t {
        Type::Infer => true,
        Type::Vec(t) | Type::Option(t) | Type::Array(t, _) => has_unknown(t),
        Type::Result(a, b) => has_unknown(a) || has_unknown(b),
        Type::Tuple(ts) | Type::Parameterized(_, ts) => ts.iter().any(has_unknown),
        _ => false,
    }
}
