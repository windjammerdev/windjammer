use super::arg_borrowing::method_is_map_key_qualified;
use super::helpers::first_arg_ownership;
use super::ref_returns::is_set_type_name;
use crate::analyzer::{FunctionSignature, OwnershipMode, SignatureRegistry};
use crate::parser::{Expression, Type};

// ── Convenience wrappers (no receiver type) ──────────────────────────────
// Used at call sites that lack receiver type context.
// Driven by stdlib signature consensus — never by expanding method-name lists.

/// Unqualified fallback: unanimous non-`MutBorrowed` self across stdlib `::{method}` keys.
/// Prefer [`is_known_readonly_qualified`] when receiver type + registry are available.
///
/// Delegates to the analyzer helper so both crates share one consensus implementation.
pub fn is_known_readonly(method: &str) -> bool {
    crate::analyzer::stdlib_method_traits::is_known_readonly(method)
}

/// Unqualified fallback: unanimous `MutBorrowed` self across stdlib `::{method}` keys.
/// Prefer [`method_mutates_receiver_qualified`] when receiver type + registry are available.
///
/// Delegates to the analyzer helper so both crates share one consensus implementation.
pub fn method_mutates_receiver(method: &str) -> bool {
    crate::analyzer::stdlib_method_traits::method_mutates_receiver(method)
}

/// HashMap/BTreeMap key methods — name classification for stdlib trait identity only.
/// Ownership / borrow decisions must use [`method_is_map_key_qualified`],
/// [`method_arg_expects_borrowed_reference_qualified`], or [`is_collection_key_lookup`].
pub fn is_map_key_method(method: &str) -> bool {
    crate::analyzer::stdlib_method_traits::is_map_key_method(method)
}

/// Deref wrappers whose methods forward to an inner map/set (`MutexGuard<HashMap<…>>`).
/// Used for signature bridge + map-key consensus — not an ownership oracle by itself.
pub fn is_map_deref_wrapper_type_name(base: &str) -> bool {
    matches!(
        base,
        "MutexGuard"
            | "RwLockReadGuard"
            | "RwLockWriteGuard"
            | "MappedMutexGuard"
            | "MappedRwLockReadGuard"
            | "MappedRwLockWriteGuard"
            | "MapCell"
            | "Ref"
            | "RefMut"
    )
}

/// Stdlib `HashMap::{method}` when the receiver is a map / map Deref wrapper, or when
/// the receiver type is unknown but `method` has conflicting first-arg ownership
/// (Owned vs Borrowed) across types — multipass `Ok(g)` after `Mutex::lock` often
/// fails to name `MutexGuard<HashMap<…>>` (P3.576).
pub fn hashmap_key_method_signature_for_wrapper(
    method: &str,
    receiver_type: Option<&str>,
    project_registry: &SignatureRegistry,
) -> Option<FunctionSignature> {
    if !is_map_key_method(method) {
        return None;
    }
    let stdlib = SignatureRegistry::stdlib();
    match receiver_type {
        Some(rt) => {
            let base = rt.split('<').next().unwrap_or(rt);
            if !is_map_deref_wrapper_type_name(base) && !is_map_type_name(base) {
                return None;
            }
        }
        None => {
            // Unknown receiver (multipass `Ok(g)` after lock often untyped):
            // - `get`/`remove`: bridge when Owned vs Borrowed conflict across types
            // - map-only key methods (`contains_key`): no Vec Owned homonym, so
            //   `suffix_has_conflicting…` is false — still bridge via HashMap consensus.
            let conflicting = project_registry
                .suffix_has_conflicting_first_arg_ownership(method, 1)
                || stdlib.suffix_has_conflicting_first_arg_ownership(method, 1);
            if conflicting {
                // ok
            } else if method_is_map_key_qualified(method, Some("HashMap"), stdlib)
                || method_is_map_key_qualified(method, Some("HashMap"), project_registry)
            {
                // Only when no non-map type registers an Owned self-method of this name.
                let owned_non_map = [project_registry, stdlib].into_iter().any(|reg| {
                    reg.signatures.iter().any(|(key, sig)| {
                        key.ends_with(&format!("::{method}"))
                            && sig.has_self_receiver
                            && first_arg_ownership(sig) == Some(OwnershipMode::Owned)
                            && key.rsplit_once("::").is_some_and(|(ty, _)| {
                                let base = ty
                                    .rsplit("::")
                                    .next()
                                    .unwrap_or(ty)
                                    .split('<')
                                    .next()
                                    .unwrap_or(ty);
                                !is_map_type_name(base) && !is_set_type_name(base)
                            })
                    })
                });
                if owned_non_map {
                    return None;
                }
            } else {
                return None;
            }
        }
    }
    if !method_is_map_key_qualified(method, Some("HashMap"), project_registry)
        && !method_is_map_key_qualified(method, Some("HashMap"), stdlib)
    {
        return None;
    }
    let key = format!("HashMap::{method}");
    project_registry
        .get_signature(&key)
        .cloned()
        .or_else(|| stdlib.get_signature(&key).cloned())
}

/// Whether a resolved type name or [`Type`] is a map collection receiver.
pub fn is_map_type_name(name: &str) -> bool {
    crate::type_classification::is_map_type_name(name)
}

pub fn is_map_type(ty: &crate::parser::Type) -> bool {
    match ty {
        crate::parser::Type::Parameterized(base, _) if is_map_type_name(base) => true,
        crate::parser::Type::Reference(inner) | crate::parser::Type::MutableReference(inner) => {
            is_map_type(inner)
        }
        crate::parser::Type::Custom(name) => is_map_type_name(name),
        _ => false,
    }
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
        if tn.chars().next().is_some_and(|c| c.is_ascii_uppercase()) {
            return format!("{tn}::{method}");
        }
    }
    method.to_string()
}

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
/// Item paths (`async_runtime::sleep_ms_blocking`) import the item directly.
/// Bare `_mod`/`_runtime` stems alias to the WJ name unless that name is a Rust keyword
/// (`async_runtime` → never `as async`; use a glob so item names stay in scope).
pub fn format_runtime_std_use(module_name: &str, rust_stem: &str, alias: Option<&str>) -> String {
    let rust_import = format!("windjammer_runtime::{rust_stem}");
    if let Some(alias_name) = alias {
        return format!("use {rust_import} as {alias_name};\n");
    }
    let is_glob = module_name.ends_with("::*");
    let stripped = module_name.strip_suffix("::*").unwrap_or(module_name);
    let wj_first = stripped.split("::").next().unwrap_or(stripped);
    let rest = stripped.strip_prefix(wj_first).unwrap_or("");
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

/// `Connection` / `&Connection` — scanned impl type that lives in a runtime module.
pub fn type_is_runtime_asref_receiver(ty: &Type) -> bool {
    let bare = match ty {
        Type::Reference(inner) | Type::MutableReference(inner) => inner.as_ref(),
        other => other,
    };
    match bare {
        Type::Custom(tn) => runtime_std_module_for_type(tn).is_some(),
        _ => false,
    }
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
