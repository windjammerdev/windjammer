//! Option reference returns: methods and types that yield `Option<&T>` or `Option<&mut T>`.

use super::signature_lookup::return_type_is;
use crate::analyzer::FunctionSignature;
use crate::parser::Type;

/// Return type is `Option<&T>` / `Option<Reference(_)>`.
pub fn method_returns_option_shared_ref(sig: &FunctionSignature) -> bool {
    return_type_is(sig, |ty| {
        matches!(
            ty,
            Type::Option(inner) if matches!(inner.as_ref(), Type::Reference(_))
        )
    })
}

/// Return type is `Option<&mut T>` / `Option<MutableReference(_)>`.
pub fn method_returns_option_mut_ref(sig: &FunctionSignature) -> bool {
    return_type_is(sig, |ty| {
        matches!(
            ty,
            Type::Option(inner) if matches!(inner.as_ref(), Type::MutableReference(_))
        )
    })
}

/// Parsed return type is `Option<&T>`.
pub fn type_is_option_shared_ref(ty: &Type) -> bool {
    matches!(
        ty,
        Type::Option(inner) if matches!(inner.as_ref(), Type::Reference(_))
    )
}

/// Parsed return type is `Option<&mut T>`.
pub fn type_is_option_mut_ref(ty: &Type) -> bool {
    matches!(
        ty,
        Type::Option(inner) if matches!(inner.as_ref(), Type::MutableReference(_))
    )
}
