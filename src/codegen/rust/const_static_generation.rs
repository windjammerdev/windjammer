//! Const and static statement code generation.

use crate::parser::*;

use super::{expression_helpers, CodeGenerator};

impl<'ast> CodeGenerator<'ast> {
    pub(in crate::codegen::rust) fn generate_const_statement(
        &mut self,
        name: &str,
        type_: &Type,
        value: &'ast Expression<'ast>,
    ) -> String {
        self.note_body_constant(name, type_);
        let mut output = self.indent();

        let rust_type = if matches!(type_, Type::String)
            && matches!(
                value,
                Expression::Literal {
                    value: Literal::String(_),
                    ..
                }
            ) {
            "&'static str".to_string()
        } else {
            self.type_to_rust(type_)
        };

        output.push_str(&format!(
            "const {}: {} = {};\n",
            name,
            rust_type,
            self.generate_expression(value)
        ));
        output
    }

    pub(in crate::codegen::rust) fn generate_static_statement(
        &mut self,
        name: &str,
        mutable: bool,
        type_: &Type,
        value: &'ast Expression<'ast>,
    ) -> String {
        let mut output = self.indent();
        if mutable {
            output.push_str(&format!(
                "static mut {}: {} = {};\n",
                name,
                self.type_to_rust(type_),
                self.generate_expression(value)
            ));
        } else {
            output.push_str(&format!(
                "static {}: {} = {};\n",
                name,
                self.type_to_rust(type_),
                self.generate_expression(value)
            ));
        }
        output
    }

    /// A module-level `const`/`static` declaration line (top level or inside an inline `mod`).
    pub(in crate::codegen::rust) fn generate_const_or_static_item(&mut self, item: &Item<'ast>) -> String {
        match item {
            Item::Const { name, is_pub, type_, value, .. } => {
                let pub_prefix = if *is_pub { "pub " } else { "" };
                if is_heap_list_type(type_) {
                    return self.generate_lazy_list_static(pub_prefix, name, type_, value);
                }
                // string constants are `&'static str`, not `String`
                let rust_type = if matches!(type_, Type::String) && matches!(value, Expression::Literal { value: Literal::String(_), .. }) {
                    "&'static str".to_string()
                } else {
                    self.type_to_rust(type_)
                };
                let v = self.generate_initializer(value);
                format!("{pub_prefix}const {name}: {rust_type} = {v};\n")
            }
            Item::Static { name, mutable, type_, value, .. } if !*mutable && is_heap_list_type(type_) => {
                self.generate_lazy_list_static("", name, type_, value)
            }
            Item::Static { name, mutable, type_, value, .. } => {
                let ty = self.type_to_rust(type_);
                let v = self.generate_initializer(value);
                if *mutable {
                    format!("static mut {name}: {ty} = {v};\n")
                } else {
                    // a compile-time evaluable static is promoted to `const`
                    let keyword = if expression_helpers::is_const_evaluable(value) { "const" } else { "static" };
                    format!("{keyword} {name}: {ty} = {v};\n")
                }
            }
            _ => String::new(),
        }
    }

    /// A module-level list (`Vec<T>`) cannot be a Rust `const`: it owns heap memory. It is emitted as a
    /// lazily initialized `static`; use sites read it as a value (`NAME.clone()`).
    fn generate_lazy_list_static(
        &mut self,
        pub_prefix: &str,
        name: &str,
        type_: &Type,
        value: &'ast Expression<'ast>,
    ) -> String {
        let ty = self.type_to_rust(type_);
        let prev_list = std::mem::replace(&mut self.array_literal_as_list, true);
        let prev_owned = std::mem::replace(&mut self.coerce_string_literals_to_owned, true);
        let v = self.generate_expression(value);
        self.array_literal_as_list = prev_list;
        self.coerce_string_literals_to_owned = prev_owned;
        format!("{pub_prefix}static {name}: std::sync::LazyLock<{ty}> = std::sync::LazyLock::new(|| {v});\n")
    }
}

/// The declared type is a growable list, which Rust cannot hold in a `const`.
pub(in crate::codegen::rust) fn is_heap_list_type(type_: &Type) -> bool {
    matches!(type_, Type::Vec(_))
}
