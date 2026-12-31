//! Windjammer std import classification, runtime `use` emission and runtime module path resolution.

use crate::analyzer::SignatureRegistry;
use crate::parser::Expression;

/// How a WJ `use std::{module}` should lower to Rust.
pub enum WjStdImportKind {
    /// Native Rust std (`collections` HashMap, `cmp`, `ops`).
    RustStd,
    /// Framework / platform modules with no crate-level `use` line.
    Skip,
    /// `windjammer_runtime::{rust_stem}` (`csv` → `csv_mod`, `net` → `platform::native::net`).
    Runtime { rust_stem: String },
}

/// Scan-driven import class for a WJ std module base (`csv`, `http`, `fs::write` → `fs`).
///
/// - Runtime `.rs` stem → `windjammer_runtime::{stem}`
/// - Native rust std overlay (`collections` HashMap, `cmp`, `ops`)
/// - WJ-only `std/*.wj` with no runtime file (dialog, …) → skip crate `use`
/// - Otherwise rustc `std::{module}` (`fmt`, `sync`, …)
pub fn classify_wj_std_import(module_base: &str) -> WjStdImportKind {
    let base = module_base.split("::").next().unwrap_or(module_base);
    if matches!(base, "collections" | "cmp" | "ops") {
        return WjStdImportKind::RustStd;
    }
    let registry = SignatureRegistry::stdlib();
    if let Some(stem) = registry.runtime_rust_stem(base) {
        return WjStdImportKind::Runtime {
            rust_stem: stem.to_string(),
        };
    }
    if registry.has_runtime_std_module(base) {
        return WjStdImportKind::Skip;
    }
    WjStdImportKind::RustStd
}

/// True when `name` cannot be a Rust `use … as {name}` alias (strict keywords).
pub fn rust_ident_is_keyword(name: &str) -> bool {
    matches!(
        name,
        "as" | "async"
            | "await"
            | "break"
            | "const"
            | "continue"
            | "crate"
            | "dyn"
            | "else"
            | "enum"
            | "extern"
            | "false"
            | "fn"
            | "for"
            | "if"
            | "impl"
            | "in"
            | "let"
            | "loop"
            | "match"
            | "mod"
            | "move"
            | "mut"
            | "pub"
            | "ref"
            | "return"
            | "self"
            | "Self"
            | "static"
            | "struct"
            | "super"
            | "trait"
            | "true"
            | "type"
            | "unsafe"
            | "use"
            | "where"
            | "while"
    )
}

/// Append `use windjammer_runtime::{stem}::{Type}` lines for scanned public types.
pub(super) fn append_runtime_exported_type_uses(
    out: &mut String,
    rust_import: &str,
    lookup_keys: &[&str],
) {
    let registry = SignatureRegistry::stdlib();
    let mut seen = std::collections::HashSet::new();
    for key in lookup_keys {
        for ty in registry.runtime_exported_types_for_module(key) {
            if seen.insert(ty.to_string()) {
                out.push_str(&format!("use {rust_import}::{ty};\n"));
            }
        }
    }
}

/// Rust `use` line for a scanned runtime stem (`csv` → `csv_mod`, `log` → `log_mod`,
/// `net` → `platform::native::net`).
///
/// Item paths (`async_runtime::sleep_ms_blocking`) import the item directly, also under another name.
/// Bare `_mod`/`_runtime` stems alias to the WJ name unless that name is a Rust keyword
/// (`async_runtime` → never `as async`; use a glob so item names stay in scope).
pub fn format_runtime_std_use(module_name: &str, rust_stem: &str, alias: Option<&str>) -> String {
    let rust_import = format!("windjammer_runtime::{rust_stem}");
    let is_glob = module_name.ends_with("::*");
    let stripped = module_name.strip_suffix("::*").unwrap_or(module_name);
    let wj_first = stripped.split("::").next().unwrap_or(stripped);
    let rest = stripped.strip_prefix(wj_first).unwrap_or("");
    if let Some(alias_name) = alias {
        return format!("use {rust_import}{rest} as {alias_name};\n");
    }
    if is_glob {
        return format!("use {rust_import}::*;\n");
    }
    if !rest.is_empty() {
        // `use std::async_runtime::sleep_ms_blocking` → item import (no keyword alias).
        return format!("use {rust_import}{rest};\n");
    }
    let renamed = rust_stem.ends_with("_mod") || rust_stem.ends_with("_runtime");
    if renamed {
        let original_name = rust_stem
            .strip_suffix("_mod")
            .or_else(|| rust_stem.strip_suffix("_runtime"))
            .unwrap_or(rust_stem);
        if rust_ident_is_keyword(original_name) {
            // Glob keeps `sleep_ms_blocking` in scope without `as async`.
            return format!("use {rust_import}::*;\n");
        }
        let mut result = format!("use {rust_import} as {original_name};\n");
        append_runtime_exported_type_uses(&mut result, &rust_import, &[original_name, rust_stem]);
        return result;
    }
    let mut result = format!("use {rust_import};\n");
    // Nested stems register exports under the full stem; WJ short name may be empty.
    append_runtime_exported_type_uses(&mut result, &rust_import, &[wj_first, rust_stem]);
    result
}

/// Scanned WJ `std::module` name (runtime `.rs` stem + `_mod`/`_runtime` aliases + `std/*.wj`).
pub fn is_runtime_std_module(name: &str) -> bool {
    SignatureRegistry::stdlib().has_runtime_std_module(name)
}

/// Any `::` segment is a scanned runtime std module (`std::db::connect`, `db::connect`).
pub fn callee_path_is_runtime_std(name: &str) -> bool {
    name.split("::").any(is_runtime_std_module)
}

/// Module segment of a callee path: `strings`, `strings::substring`, `std::strings::len`.
pub fn runtime_module_segment_from_callee_path(name: &str) -> &str {
    let parts: Vec<&str> = name.split("::").collect();
    match parts.as_slice() {
        ["std", m, ..] => m,
        [m, ..] => m,
        [] => name,
    }
}

/// Stdlib struct types that lower to a `windjammer_runtime` module (scanned `impl Type`).
pub fn runtime_std_module_for_type(type_name: &str) -> Option<&'static str> {
    SignatureRegistry::stdlib().runtime_module_for_type(type_name)
}

/// Resolve the runtime std module for call-site borrow decisions.
pub fn resolve_runtime_std_module<'a>(
    callee_module: &'a str,
    receiver_type: Option<&str>,
) -> &'a str {
    if is_runtime_std_module(callee_module) {
        return callee_module;
    }
    if let Some(tn) = receiver_type {
        if let Some(m) = runtime_std_module_for_type(tn) {
            return m;
        }
    }
    callee_module
}

/// Build `Module::method` / `Type::method` for signature/IR lookup at call sites.
///
/// Only treat an identifier as a runtime module when it was imported (`use std::…`).
/// Never match bare lowercase names against a hardcoded/scanned module list — locals
/// named `json` / `server` must stay instance method calls (`json.find`, `server.serve`).
pub fn module_qualified_method_name(
    receiver_type_name: Option<&str>,
    object: &Expression,
    method: &str,
    is_imported_runtime_std_module: impl Fn(&str) -> bool,
) -> String {
    if let Expression::Identifier { name, .. } = object {
        if is_imported_runtime_std_module(name) {
            return format!("{name}::{method}");
        }
        // Multipass may resolve `json.is_array` before import tracking is visible to
        // this CodeGenerator. When `{name}::{method}` exists in the runtime/stdlib
        // scanner baseline, prefer that key over a bare method (homonym-safe: full key).
        if name.chars().next().is_some_and(|c| c.is_ascii_lowercase()) {
            let key = format!("{name}::{method}");
            let stdlib = SignatureRegistry::stdlib();
            if stdlib.get_signature(&key).is_some() || stdlib.get_fallback_signature(&key).is_some()
            {
                return key;
            }
        }
        if name.chars().next().is_some_and(|c| c.is_uppercase()) {
            return format!("{name}::{method}");
        }
    }
    if let Some(tn) = receiver_type_name {
        if crate::type_classification::is_type_path(tn) {
            return format!("{tn}::{method}");
        }
    }
    method.to_string()
}

/// WJ std stub keys to try when resolving runtime Rust method names (`fs::DirEntry::name`).
pub fn runtime_emit_method_lookup_keys(type_base: &str, method: &str) -> Vec<String> {
    let base = type_base.rsplit("::").next().unwrap_or(type_base);
    let mut keys = Vec::new();
    if let Some(module) = runtime_std_module_for_type(base) {
        keys.push(format!("{module}::{base}::{method}"));
    }
    keys.push(format!("{base}::{method}"));
    keys
}

/// Resolve WJ method name → runtime Rust segment for a receiver type base (`DirEntry` → `file_name`).
pub fn resolve_runtime_emit_method_name_for_type(
    type_base: &str,
    method: &str,
    local: &SignatureRegistry,
    global: Option<&SignatureRegistry>,
) -> Option<String> {
    for key in runtime_emit_method_lookup_keys(type_base, method) {
        if let Some(emit) =
            SignatureRegistry::resolve_runtime_emit_method_name_chain(&key, local, global)
        {
            return Some(emit);
        }
    }
    None
}
