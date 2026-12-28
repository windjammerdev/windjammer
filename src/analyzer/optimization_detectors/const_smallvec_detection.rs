//! Const-evaluability checks, and the const/static and `SmallVec` stubs.

use crate::parser::*;

use super::super::{AnalyzedFunction, Analyzer, ConstStaticOptimization, SmallVecOptimization};

impl<'ast> Analyzer<'ast> {
    pub(in crate::analyzer) fn detect_const_static_opportunities(
        &self,
        _func: &AnalyzedFunction,
    ) -> Vec<ConstStaticOptimization> {
        Vec::new()
    }

    #[allow(clippy::only_used_in_recursion)]
    pub(in crate::analyzer) fn is_const_evaluable(&self, expr: &Expression) -> bool {
        match expr {
            Expression::Literal { .. } => true,
            Expression::Binary { left, right, .. } => {
                self.is_const_evaluable(left) && self.is_const_evaluable(right)
            }
            Expression::Unary { operand, .. } => self.is_const_evaluable(operand),
            Expression::StructLiteral { fields, .. } => {
                fields.iter().all(|(_, expr)| self.is_const_evaluable(expr))
            }
            Expression::Identifier { .. } => false,
            Expression::Call { .. } => false,
            Expression::FieldAccess { .. } => false,
            Expression::MethodCall { .. } => false,
            _ => false,
        }
    }

    /// None: the Rust backend turned these hints off (a `SmallVec` local does not fit a `Vec` result), so nothing reads
    /// them.
    pub(in crate::analyzer) fn detect_smallvec_opportunities(
        &self,
        _func: &FunctionDecl,
    ) -> Vec<SmallVecOptimization> {
        Vec::new()
    }
}
