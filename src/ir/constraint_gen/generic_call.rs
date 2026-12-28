//! TY-CALL-GENERIC: a call of a function that declares type parameters (`fn keep<T>(xs: Vec<T>) -> Vec<T>`). At one call
//! each type parameter is one type, so the arguments and the result that mention it are related by structure:
//! `keep(bytes)[0] == 200` compares two `u8`s. The type parameters come from the declaration (`Type::Generic`).

use super::structure::SurfaceGenerics;
use super::*;

impl<'a, 'ast> AstConstraintWalker<'a, 'ast> {
    /// The type parameters `sig` mentions, with no variable yet: one set per call.
    pub(super) fn call_generics(sig: &FunctionSignature) -> SurfaceGenerics {
        let mut names = std::collections::BTreeSet::new();
        for t in sig.formal_param_types.iter().chain(&sig.param_types).chain(&sig.return_type) {
            numeric::collect_generics(t, &mut names);
        }
        SurfaceGenerics::with_rule(&names, "TY-CALL-GENERIC")
    }

    /// The result of a call whose declared return type mentions a type parameter. A parameter no argument fixes (only a
    /// receiver or a turbofish does, `b.first()` on a `Boxed<u8>`) has a width the walk does not see: it is opaque.
    pub(super) fn bind_generic_result(&mut self, sig: &FunctionSignature, result: ConstraintVar, mut generics: SurfaceGenerics) {
        let Some(ret) = sig.return_type.as_ref().filter(|t| numeric::contains_generic(t)) else { return };
        let from_arguments: std::collections::BTreeSet<String> = generics.vars.keys().cloned().collect();
        self.bind_surface_type(ret, result, &mut generics, &None);
        let unseen = generics.vars.iter().filter(|(name, _)| !from_arguments.contains(*name)).map(|(_, v)| *v);
        self.numeric_unmodelled.opaque.extend(unseen);
    }
}
