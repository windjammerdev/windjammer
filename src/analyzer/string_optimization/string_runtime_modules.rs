//! Calls into the string runtime modules, and the text parameters they lend.

use crate::analyzer::Analyzer;
use crate::parser::{Expression, Type};

impl<'ast> Analyzer<'ast> {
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
