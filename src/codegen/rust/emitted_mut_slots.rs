//! Which arguments of a call the callee's emitted Rust takes as `&mut T`.
//!
//! `function_emitted_mut_arg_indices` holds a free function under its bare name (and its module path) and a method
//! under `Type::method` only. A method that shares its name with a free function therefore never reads the bare key:
//! that entry describes the function.

use super::CodeGenerator;
use crate::analyzer::FunctionSignature;
use crate::parser::Type;

impl<'ast> CodeGenerator<'ast> {
    /// Whether argument `arg_index` of a call of `callee`, resolved to `sig`, is emitted as `&mut T`.
    pub(in crate::codegen::rust) fn callee_emits_mut_slot(
        &self,
        callee: &str,
        sig: Option<&FunctionSignature>,
        arg_index: usize,
    ) -> bool {
        let table = &self.function_emitted_mut_arg_indices;
        let method = sig.filter(|s| s.has_self_receiver);
        let slots = match method {
            Some(m) => [callee, m.name.as_str()]
                .into_iter()
                .filter(|key| key.contains("::"))
                .find_map(|key| table.get(key))
                .or_else(|| {
                    let leaf = callee.rsplit("::").next().unwrap_or(callee);
                    table.get(&format!("{}::{leaf}", receiver_type_leaf(m)?))
                }),
            None => table
                .get(callee)
                .or_else(|| table.get(callee.rsplit("::").next()?)),
        };
        slots.is_some_and(|s| s.contains(&arg_index))
    }

    /// [`Self::callee_emits_mut_slot`] for `recv.method(..)` where the receiver's type is known by name.
    pub(in crate::codegen::rust) fn method_emits_mut_slot(
        &self,
        receiver_type: &str,
        method: &str,
        arg_index: usize,
    ) -> bool {
        self.function_emitted_mut_arg_indices
            .get(&format!("{receiver_type}::{method}"))
            .is_some_and(|s| s.contains(&arg_index))
    }
}

/// The type whose method `sig` declares, from its receiver slot (`&Grid` for `Grid::set`).
fn receiver_type_leaf(sig: &FunctionSignature) -> Option<&str> {
    let mut ty = sig.param_types.first()?;
    while let Type::Reference(inner) | Type::MutableReference(inner) = ty {
        ty = inner;
    }
    match ty {
        Type::Custom(name) | Type::Parameterized(name, _) => {
            Some(crate::type_classification::type_name_leaf(name)).filter(|n| *n != "Self")
        }
        _ => None,
    }
}
