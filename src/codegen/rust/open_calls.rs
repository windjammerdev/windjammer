//! Method calls on a value whose type the generator does not know, or whose named type the program does not declare (a
//! type of a Rust library: `cli::backend_refusal` knows whether a surface declares the method). The front end has nothing
//! to judge such a call by: it is written as it stands and Rust's type check of the generated code decides. The list
//! travels in the file's source map, so a refusal at one of these calls is told apart from a defect of the generated code.

use super::CodeGenerator;
use crate::parser::Expression;
use crate::source_map::{Location, OpenCall};

impl<'ast> CodeGenerator<'ast> {
    pub(in crate::codegen::rust) fn note_open_call(
        &mut self,
        object: &Expression<'ast>,
        method: &str,
        location: &Option<Location>,
    ) {
        if !self.config.emit_source_maps {
            return;
        }
        let Some(function) = self.current_function_name.clone() else {
            return;
        };
        // `strings.split(..)`, `Deck.new()`: a function of a module or a type, not a method of a value
        let on_a_path = matches!(object, Expression::Identifier { name, .. } if self.identifier_is_static_call_root(name));
        if on_a_path {
            return;
        }
        // a type of the program declares its methods
        let on_type = self.infer_type_name(object);
        let judged = match &on_type {
            Some(ty) => self.struct_field_types.contains_key(ty),
            None => self.infer_expression_type(object).is_some(),
        };
        if judged {
            return;
        }
        // an expression inside `${..}` has no file: its line is the interpolation's own
        let wj_line = location
            .as_ref()
            .filter(|l| !l.file.as_os_str().is_empty())
            .map(|l| l.line);
        self.open_calls.insert(OpenCall {
            in_type: self
                .in_impl_block
                .then(|| self.current_struct_name.clone())
                .flatten(),
            function,
            on_type,
            method: method.to_string(),
            wj_line,
        });
    }
}
