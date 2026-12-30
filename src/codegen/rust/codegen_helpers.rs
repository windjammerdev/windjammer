//! Codegen Helper Functions
//!
//! Pure utility functions for code generation tasks like location extraction
//! and where-clause formatting. These functions have no state dependencies
//! and can be used independently.

use crate::parser::{Expression, ImplBlock, Item, Statement};
use crate::source_map::Location;
use std::collections::HashMap;

/// Extract location from an Expression
///
/// Returns the location information attached to the expression, if any.
/// Used for error reporting and source mapping.
pub fn get_expression_location(expr: &Expression) -> Option<Location> {
    expr.location().clone()
}

/// Extract location from a Statement
///
/// Returns the location information attached to the statement, if any.
/// Used for error reporting and source mapping.
pub fn get_statement_location(stmt: &Statement) -> Option<Location> {
    stmt.location().clone()
}

/// Extract location from an Item
///
/// Returns the location information attached to the item, if any.
/// Used for error reporting and source mapping.
pub fn get_item_location(item: &Item) -> Option<Location> {
    item.location().clone()
}

/// Format where clause for Rust output
///
/// Converts a list of type parameter constraints into a properly formatted
/// where clause for generated Rust code.
///
/// # Examples
/// - Empty: `""` (no where clause)
/// - Single: `[("T", ["Display"])]` → `"\nwhere\n    T: Display"`
/// - Multiple bounds: `[("T", ["Display", "Clone"])]` → `"\nwhere\n    T: Display + Clone"`
/// - Multiple params: `[("T", ["Display"]), ("U", ["Debug"])]` → `"\nwhere\n    T: Display,\n    U: Debug"`
pub fn format_where_clause(where_clause: &[(String, Vec<String>)]) -> String {
    if where_clause.is_empty() {
        return String::new();
    }

    let clauses: Vec<String> = where_clause
        .iter()
        .map(|(type_param, bounds)| format!("    {}: {}", type_param, bounds.join(" + ")))
        .collect();

    format!("\nwhere\n{}", clauses.join(",\n"))
}

/// When `parent::symbol` is written but `symbol` lives in a child module file
/// (`parent/child/symbol` from the library layout), Rust needs `parent::child::symbol`.
///
/// Built from multipass sources: for module path `[..., parent, child]` and an `extern fn`
/// or `struct` in that file, maps `(parent, symbol) -> child`. Conflicting definitions
/// (same parent + symbol from different children) are dropped from the map.
pub fn qualify_parent_child_external_path(
    map: &HashMap<(String, String), String>,
    path: &str,
) -> String {
    if map.is_empty() || !path.contains("::") {
        return path.to_string();
    }
    let parts: Vec<&str> = path.split("::").collect();
    if parts.len() == 2 {
        if let Some(child) = map.get(&(parts[0].to_string(), parts[1].to_string())) {
            return format!("{}::{}::{}", parts[0], child, parts[1]);
        }
    } else if parts.len() == 3 && parts[0] == "crate" {
        if let Some(child) = map.get(&(parts[1].to_string(), parts[2].to_string())) {
            return format!("crate::{}::{}::{}", parts[1], child, parts[2]);
        }
    }
    path.to_string()
}

/// Rust requires `impl<T> Uniform<T>` when the user writes `impl Uniform<T>` without `impl<T>`.
/// Returns type parameter names to place after `impl` (e.g. `["T"]`), or `None` if not applicable.
pub fn infer_impl_header_type_params_from_type_name(type_name: &str) -> Option<Vec<String>> {
    let open = type_name.find('<')?;
    let close = type_name.rfind('>')?;
    if close <= open || close + 1 != type_name.len() {
        return None;
    }
    let inner = type_name[open + 1..close].trim();
    if inner.is_empty() {
        return None;
    }
    let params: Vec<String> = inner
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if params.is_empty() {
        return None;
    }
    if !params.iter().all(|p| is_simple_rust_type_parameter_name(p)) {
        return None;
    }
    Some(params)
}

fn is_simple_rust_type_parameter_name(p: &str) -> bool {
    !p.is_empty()
        && p.chars().next().is_some_and(|c| c.is_ascii_uppercase())
        && p.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Declared struct name for field-map lookup (`ObjectPool<T>` → `ObjectPool`).
pub fn struct_decl_base_name(type_name: &str) -> &str {
    type_name.split('<').next().unwrap_or(type_name)
}

/// Type parameters declared on an `impl` block (explicit `impl<T>` or inferred `impl ComponentArray<T>`).
pub fn impl_block_type_param_names(impl_block: &ImplBlock<'_>) -> Vec<String> {
    if !impl_block.type_params.is_empty() {
        impl_block
            .type_params
            .iter()
            .map(|p| p.name.clone())
            .collect()
    } else {
        infer_impl_header_type_params_from_type_name(&impl_block.type_name).unwrap_or_default()
    }
}

/// Merge `where` clauses, deduplicating trait bounds per type parameter.
pub fn merge_where_clauses(
    mut base: Vec<(String, Vec<String>)>,
    extra: Vec<(String, Vec<String>)>,
) -> Vec<(String, Vec<String>)> {
    for (param, bounds) in extra {
        if let Some((_, existing)) = base.iter_mut().find(|(p, _)| p == &param) {
            for b in bounds {
                if !existing.contains(&b) {
                    existing.push(b);
                }
            }
        } else {
            base.push((param, bounds));
        }
    }
    base
}

#[cfg(test)]
mod codegen_helpers_tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn qualify_inserts_child_module_segment() {
        let mut m = HashMap::new();
        m.insert(
            ("ffi".to_string(), "tilemap_check_collision".to_string()),
            "api".to_string(),
        );
        assert_eq!(
            qualify_parent_child_external_path(&m, "ffi::tilemap_check_collision"),
            "ffi::api::tilemap_check_collision"
        );
        assert_eq!(
            qualify_parent_child_external_path(&m, "crate::ffi::tilemap_check_collision"),
            "crate::ffi::api::tilemap_check_collision"
        );
    }

    #[test]
    fn infer_impl_params_from_uniform_t() {
        assert_eq!(
            infer_impl_header_type_params_from_type_name("Uniform<T>"),
            Some(vec!["T".to_string()])
        );
    }

    #[test]
    fn struct_decl_base_name_strips_type_args() {
        assert_eq!(struct_decl_base_name("ObjectPool<T>"), "ObjectPool");
        assert_eq!(struct_decl_base_name("Vec<i32>"), "Vec");
        assert_eq!(struct_decl_base_name("Foo"), "Foo");
    }

    #[test]
    fn infer_impl_params_rejects_concrete_type_args() {
        assert!(infer_impl_header_type_params_from_type_name("Vec<i32>").is_none());
    }
}
