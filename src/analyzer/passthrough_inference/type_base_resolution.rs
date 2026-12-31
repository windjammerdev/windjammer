//! Struct and type-base resolution helpers for passthrough inference.

use crate::analyzer::Analyzer;
use crate::parser::*;
use std::collections::HashMap;

impl<'ast> Analyzer<'ast> {
    pub(crate) fn strip_type_generics(name: &str) -> String {
        name.split('<').next().unwrap_or(name).to_string()
    }

    /// Resolve struct field map using module-qualified keys (`dialogue::tree::DialogueNodeTree`).
    pub(crate) fn lookup_struct_fields_for_type(
        &self,
        type_name: &str,
    ) -> Option<&HashMap<String, Type>> {
        crate::type_inference::struct_field_registry::lookup_struct_field_map(
            &self.global_struct_field_types,
            type_name,
            &HashMap::new(),
            &self.struct_defining_module_paths,
        )
    }

    /// Structural type name used as `SignatureRegistry` keys (`Inventory`, `Merchant`, …).
    pub(crate) fn type_to_struct_base(ty: &Type) -> Option<String> {
        crate::type_classification::type_to_registry_base(ty)
    }

    pub(super) fn resolve_index_element_type(
        &self,
        _collection_type_name: &str,
        object: &Expression,
        func: &FunctionDecl<'ast>,
    ) -> Option<String> {
        // Resolve the actual Type of the collection (e.g. Vec<DialogueConsequence>)
        // by tracing through the expression to find the declaring field/param type.
        let full_type = match object {
            Expression::FieldAccess {
                object: inner,
                field,
                ..
            } => {
                let inner_base = self.infer_receiver_type_base(inner, func)?;
                self.lookup_struct_fields_for_type(&inner_base)
                    .and_then(|m| m.get(field.as_str()))
                    .cloned()
            }
            Expression::Identifier { name, .. } => func
                .parameters
                .iter()
                .find(|p| &p.name == name)
                .map(|p| p.type_.clone()),
            _ => None,
        }?;
        // Extract the element type from Vec<T>, Array<T>, etc.
        match &full_type {
            Type::Array(inner, _) => Self::type_to_struct_base(inner),
            Type::Parameterized(_, params) if !params.is_empty() => {
                Self::type_to_struct_base(&params[0])
            }
            _ => None,
        }
    }

    pub(crate) fn type_base_for_qualified_sig_lookup(ty: &Type) -> Option<String> {
        Self::type_to_struct_base(ty)
    }

    /// Registry lookup key matching `SignatureRegistry` (`Type::method`), not ambiguous `method` alone.
    pub(crate) fn qualified_method_registry_key(
        &self,
        object: &Expression,
        method: &str,
        func: &FunctionDecl<'ast>,
    ) -> String {
        self.infer_receiver_type_base(object, func)
            .map(|base| format!("{}::{}", base, method))
            .unwrap_or_else(|| method.to_string())
    }

    /// Registry key for a MethodCall callee: typed receiver → `Type::method`, otherwise
    /// module/path free call → `strings::len` / `std::strings::len`.
    pub(crate) fn module_or_type_qualified_callee_key(
        &self,
        object: &Expression,
        method: &str,
        func: &FunctionDecl<'ast>,
    ) -> String {
        if let Some(base) = self.infer_receiver_type_base(object, func) {
            return format!("{}::{}", base, method);
        }
        if self.receiver_is_value(object) {
            return method.to_string();
        }
        // Untyped path receiver: `strings.len` / `crate::util.helper` → qualified free fn.
        if let Some(prefix) = self.extract_function_name(object) {
            return format!("{}::{}", prefix, method);
        }
        method.to_string()
    }

    pub(super) fn root_identifier_name(expr: &Expression<'_>) -> Option<String> {
        match expr {
            Expression::Identifier { name, .. } => Some(name.clone()),
            Expression::FieldAccess { object, .. } | Expression::Index { object, .. } => {
                Self::root_identifier_name(object)
            }
            _ => None,
        }
    }

    pub(super) fn resolve_field_chain_type_from_param(
        &self,
        param_type: &Type,
        expr: &Expression,
    ) -> Option<Type> {
        match expr {
            Expression::Identifier { .. } => Some(param_type.clone()),
            Expression::FieldAccess { object, field, .. } => {
                let parent_ty = self.resolve_field_chain_type_from_param(param_type, object)?;
                let type_name = match parent_ty {
                    Type::Custom(n) => n,
                    Type::Reference(inner) | Type::MutableReference(inner) => match *inner {
                        Type::Custom(n) => n,
                        _ => return None,
                    },
                    _ => return None,
                };
                self.lookup_struct_fields_for_type(&type_name)?
                    .get(field.as_str())
                    .cloned()
            }
            _ => None,
        }
    }
}
