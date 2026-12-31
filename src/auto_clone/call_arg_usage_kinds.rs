//! How a call argument uses its value, from the callee formal.

use super::{AutoCloneAnalysis, UsageKind};
use crate::parser::*;

impl AutoCloneAnalysis {
    pub(super) fn callee_name_from_call_function(function: &Expression) -> Option<String> {
        match function {
            Expression::Identifier { name, .. } => Some(name.clone()),
            Expression::FieldAccess { object, field, .. } => {
                Self::callee_name_from_call_function(object).map(|base| format!("{base}::{field}"))
            }
            _ => None,
        }
    }

    /// Field-extract demotes Move→Read only for shared-ref formals. Owned WJ
    /// formals that match/project (`value_tag(value: Value)`) still move — callers
    /// must `.clone()` on reuse (regression-063).
    pub(super) fn sig_arg_is_field_extract_shared_borrow(
        sig: &crate::analyzer::FunctionSignature,
        param_idx: usize,
    ) -> bool {
        let field_extract = sig
            .field_extract_params
            .as_ref()
            .and_then(|flags| flags.get(param_idx))
            .copied()
            .unwrap_or(false);
        if !field_extract {
            return false;
        }
        match sig
            .emitted_rust_ref_params
            .as_ref()
            .and_then(|flags| flags.get(param_idx))
            .copied()
        {
            Some(true) => return true,
            Some(false) => return false,
            None => {}
        }
        // Bare WJ source formals (`value: Value`) still move — even when analyzer marks
        // Borrowed from match/field reads. Only explicit `&T` formals field-extract as Read.
        if !sig.formal_param_types.is_empty() {
            sig.formal_param_types.get(param_idx).is_some_and(|t| {
                matches!(
                    t,
                    crate::parser::Type::Reference(_) | crate::parser::Type::MutableReference(_)
                )
            })
        } else {
            false
        }
    }

    /// True when a method formal at `param_idx` is emitted / declared as shared borrow.
    pub(super) fn sig_arg_is_shared_borrow_formal(
        sig: &crate::analyzer::FunctionSignature,
        param_idx: usize,
    ) -> bool {
        if Self::sig_arg_is_field_extract_shared_borrow(sig, param_idx) {
            return true;
        }
        match sig
            .emitted_rust_ref_params
            .as_ref()
            .and_then(|flags| flags.get(param_idx))
            .copied()
        {
            Some(true) => return true,
            Some(false) => return false,
            None => {}
        }
        if !sig.formal_param_types.is_empty() {
            if sig.formal_param_types.get(param_idx).is_some_and(|t| {
                matches!(
                    t,
                    crate::parser::Type::Reference(_) | crate::parser::Type::MutableReference(_)
                )
            }) {
                return true;
            }
            // Bare WJ owned formal (`txn: Txn`) — move even if analyzer marked Borrowed.
            if sig.formal_param_types.get(param_idx).is_some() {
                return false;
            }
        }
        matches!(
            sig.param_ownership.get(param_idx),
            Some(
                crate::analyzer::OwnershipMode::Borrowed
                    | crate::analyzer::OwnershipMode::MutBorrowed
            )
        )
    }

    pub(super) fn free_call_arg_usage_kind(
        function: &Expression,
        arg_index: usize,
        arg_count: usize,
        registry: Option<&crate::analyzer::SignatureRegistry>,
    ) -> UsageKind {
        let Some(registry) = registry else {
            return UsageKind::Move;
        };
        let Some(callee_name) = Self::callee_name_from_call_function(function) else {
            return UsageKind::Move;
        };
        Self::free_call_arg_usage_kind_by_name(&callee_name, arg_index, arg_count, registry)
    }
}
