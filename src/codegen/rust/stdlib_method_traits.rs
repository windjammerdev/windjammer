//! Signature-driven method behavior queries.
//!
//! Every query first attempts a type-qualified lookup in `SignatureRegistry`
//! (e.g. `Vec::push`), deriving the answer from `FunctionSignature` fields.
//! For non-derivable behaviors (strip-redundant, desugar, ambiguity guards),
//! small const tables live in `rust_stdlib_annotations`.

pub use crate::analyzer::stdlib_method_traits::{
    float_primitive_name, method_float_args_match_receiver, method_preserves_float_receiver,
};

mod arg_borrowing;
mod helpers;
mod receiver_queries;
mod ref_returns;
mod runtime_borrow;
mod std_imports;

pub use arg_borrowing::*;
pub use helpers::*;
pub use receiver_queries::*;
pub use ref_returns::*;
pub use runtime_borrow::*;
pub use std_imports::*;

#[cfg(test)]
mod p3654_crypto_borrow_contract;
#[cfg(test)]
mod pattern_registry_tests;
