//! A comparison of two integer types (NUM-COMPARE), printed as a comparison of their values.

use crate::codegen::rust::solver_widths::int_width_as_type;
use crate::codegen::rust::{operators::binary_op_to_rust, CodeGenerator};
use crate::ir::node::parser_type_to_base_type;
use crate::parser::{BinaryOp, Expression, Type};
use crate::type_inference::int_conversion_table::IntWidth;

impl<'ast> CodeGenerator<'ast> {
    pub(in crate::codegen::rust) fn generate_binary(
        &mut self,
        left: &Expression<'ast>,
        op: &BinaryOp,
        right: &Expression<'ast>,
    ) -> String {
        self.compare_mixed_widths(left, op, right)
            .unwrap_or_else(|| self.generate_binary_expression(left, op, right))
    }

    /// `i < n` whose sides have two integer types of their own, in a type that holds both: `(i as i128) < (n as i128)`.
    /// One side cast to the other's type is another number where it does not fit: `usize::MAX as i64` is -1, and
    /// `-1 as u64` is the largest `u64`. `None` where the sides have one type.
    fn compare_mixed_widths(
        &mut self,
        left: &Expression<'ast>,
        op: &BinaryOp,
        right: &Expression<'ast>,
    ) -> Option<String> {
        use BinaryOp::{Eq, Ge, Gt, Le, Lt, Ne};
        if !matches!(op, Eq | Ne | Lt | Le | Gt | Ge) {
            return None;
        }
        let (l, r, common) = self.mixed_comparison_widths(left, right)?;
        let left = self.compared_side(op, left, false, l, common);
        let right = self.compared_side(op, right, true, r, common);
        Some(format!("{left} {} {right}", binary_op_to_rust(op)))
    }

    fn compared_side(
        &mut self,
        op: &BinaryOp,
        side: &Expression<'ast>,
        is_right: bool,
        own: IntWidth,
        common: IntWidth,
    ) -> String {
        let own_type = Type::Custom(own.rust_name().to_string());
        let slot = int_width_as_type(&parser_type_to_base_type(&own_type));
        let outer = std::mem::replace(&mut self.assignment_int_target_type, slot);
        let mut printed = self.generate_binary_operand(op, side, is_right, true);
        self.assignment_int_target_type = outer;
        if self.is_borrowed_copy_value(side) && !printed.starts_with('*') {
            printed.insert(0, '*');
        }
        let one_term = !matches!(
            side,
            Expression::Binary { .. } | Expression::Unary { .. } | Expression::Cast { .. }
        );
        match common.rust_name() {
            _ if own == common => printed,
            t if one_term => format!("({printed} as {t})"),
            t => format!("(({printed}) as {t})"),
        }
    }
}
