//! Type arguments of a call of a generic method. Go infers them from the arguments alone, so a generic that only the result
//! mentions (`fn new_list<T>(self) -> Vec<T>` of `std::arena`) has to be written.

use super::Go;
use crate::codegen::portable::env::{bind_generics, mentions};
use crate::codegen::portable::ir::*;
use crate::codegen::portable::ty::Ty;

/// A method call: the method's declaration, the type it is declared on, and the types of the call.
pub(super) struct MethodCall<'a> {
    pub f: &'a PFn,
    pub owner: &'a str,
    pub recv: &'a Ty,
    pub args: &'a [PExpr],
    pub ret: &'a Ty,
}

impl<'m> Go<'m> {
    /// The generics of the struct or enum `owner`.
    fn owner_generics(&self, owner: &str) -> &'m [String] {
        let of_struct = self
            .m
            .structs
            .iter()
            .find(|s| s.name == owner)
            .map(|s| s.type_params.as_slice());
        of_struct
            .or_else(|| {
                self.m
                    .enums
                    .iter()
                    .find(|e| e.name == owner)
                    .map(|e| e.type_params.as_slice())
            })
            .unwrap_or(&[])
    }

    /// `[T, U]` when Go cannot infer the type arguments from the arguments (empty when it can, or when a type is not known).
    pub(super) fn method_type_args(&self, call: &MethodCall) -> PResult<String> {
        let owner = self.owner_generics(call.owner);
        let inferred = |g: &String| call.f.params.iter().any(|p| mentions(&p.ty, g));
        if call.f.type_params.iter().all(inferred) {
            return Ok(String::new());
        }
        let generics: Vec<String> = owner.iter().chain(&call.f.type_params).cloned().collect();
        let mut bound: Vec<Option<Ty>> = vec![None; generics.len()];
        if let Ty::Adt(_, args) = call.recv {
            for (slot, arg) in bound.iter_mut().zip(args).take(owner.len()) {
                *slot = Some(arg.clone());
            }
        }
        for (p, a) in call.f.params.iter().zip(call.args) {
            bind_generics(&p.ty, &a.ty, &generics, &mut bound, false);
        }
        bind_generics(&call.f.ret, call.ret, &generics, &mut bound, false);
        let Some(bound) = bound
            .into_iter()
            .collect::<Option<Vec<Ty>>>()
            .filter(|b| !b.contains(&Ty::Unknown))
        else {
            return Ok(String::new());
        };
        let printed: PResult<Vec<String>> = bound.iter().map(|t| self.ty(t)).collect();
        Ok(format!("[{}]", printed?.join(", ")))
    }
}
