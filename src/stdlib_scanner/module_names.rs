//! Which `std` module a runtime file is: crate-root stems, `platform::native` leaves and the `std/*.wj` names, registered
//! so an import path classifies as a runtime module.

use super::SignatureRegistry;

/// Leaf of `platform::native::{leaf}` (path shape only).
fn platform_native_leaf(rust_stem: &str) -> Option<&str> {
    let parts: Vec<&str> = rust_stem.split("::").collect();
    match parts.as_slice() {
        ["platform", "native", leaf] if !leaf.is_empty() && *leaf != "mod" => Some(*leaf),
        _ => None,
    }
}

/// Leaf of `platform::native::{leaf}` when no crate-root `{leaf}.rs` owns the WJ name.
pub(super) fn platform_native_leaf_for_wj_alias(rust_stem: &str) -> Option<&str> {
    let leaf = platform_native_leaf(rust_stem)?;
    if crate_root_runtime_module_exists(leaf) {
        None
    } else {
        Some(leaf)
    }
}

fn crate_root_runtime_module_exists(leaf: &str) -> bool {
    crate::embedded_assets::text(
        crate::embedded_assets::Asset::RuntimeCrate,
        &format!("src/{leaf}.rs"),
    )
    .is_some()
}

/// `platform::native::{leaf}` → WJ leaf alias when crate-root does not define `{leaf}.rs`.
pub(super) fn maybe_register_platform_leaf_alias(
    registry: &mut SignatureRegistry,
    rust_stem: &str,
) {
    if let Some(leaf) = platform_native_leaf_for_wj_alias(rust_stem) {
        registry.register_runtime_stem_alias(leaf, rust_stem);
    }
}

/// Lowercase `module::fn` keys (and `_mod` / `_runtime` aliases) → runtime module set.
pub(super) fn register_runtime_modules_from_signature_keys(registry: &mut SignatureRegistry) {
    let keys: Vec<String> = registry.signatures.keys().cloned().collect();
    for name in keys {
        if let Some((module, _)) = name.split_once("::") {
            if module
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_lowercase())
            {
                registry.register_runtime_std_module(module);
            }
        }
    }
}

/// WJ `std/*.wj` and `std/*/mod.wj` stems (`async`, `process`, …) so aliases that
/// have no matching runtime file stem still classify as runtime std modules.
pub(super) fn register_wj_std_module_names(registry: &mut SignatureRegistry) {
    for (rel, _) in crate::embedded_assets::files(crate::embedded_assets::Asset::StdWj) {
        // `std/<stem>.wj` or `std/<stem>/mod.wj`, from the copy baked into the binary
        let stem = match rel.split_once('/') {
            None => rel.strip_suffix(".wj"),
            Some((dir, "mod.wj")) => Some(dir),
            Some(_) => None,
        };
        if let Some(stem) = stem.filter(|s| is_wj_std_module_stem(s)) {
            registry.register_runtime_std_module(stem);
        }
    }
}

fn is_wj_std_module_stem(stem: &str) -> bool {
    !stem.ends_with("_test") && stem != "test_simple" && stem != "basic_test"
}
