//! The registry holds the text type as `Type::String` and nothing else: what the later stages ask of a signature.

use super::FunctionSignature;

impl FunctionSignature {
    /// True when a type of this signature is the text type under a name (see `Type::names_the_text_type`). The receiver is
    /// left out: a method of the program's own `struct String` has that type.
    pub fn names_the_text_type(&self) -> bool {
        let receiver = self.self_receiver_slot_count();
        self.param_types
            .iter()
            .skip(receiver)
            .chain(self.formal_param_types.iter().skip(receiver))
            .chain(&self.return_type)
            .any(|t| t.names_the_text_type())
    }
}
