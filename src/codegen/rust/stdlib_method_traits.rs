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
mod arg_kinds;
mod collection_types;
mod map_key_queries;
mod receiver_mutation;
mod ref_returns;
mod return_shape;
mod runtime_borrow;
mod signature_lookup;
mod std_imports;
mod type_predicates;

pub use arg_borrowing::*;
pub use arg_kinds::*;
pub use collection_types::*;
pub use map_key_queries::*;
pub use receiver_mutation::*;
pub use ref_returns::*;
pub use return_shape::*;
pub use runtime_borrow::*;
pub use signature_lookup::*;
pub use std_imports::*;
pub(crate) use type_predicates::*;

#[cfg(test)]
mod arg_borrowing_tests;
#[cfg(test)]
mod map_key_tests;
#[cfg(test)]
mod receiver_mutation_tests;
#[cfg(test)]
mod runtime_borrow_tests;
#[cfg(test)]
mod std_imports_tests;
