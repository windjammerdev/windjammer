//! Combining registries and comparing signature ownership.

use super::*;

impl SignatureRegistry {
    /// BUG #8 FIX: Merge signatures from another registry.
    /// Detects collisions when different registries provide different
    /// param types for the same key (namespace collision from different modules).
    pub fn merge(&mut self, other: &SignatureRegistry) {
        for (name, sig) in &other.signatures {
            if let Some(existing) = self.signatures.get(name) {
                // A bare (unqualified) key is a free function. A method that happens to share
                // its name registers a Self-receiver signature under the same bare key in
                // another module; it must never replace the free function's formals.
                if !name.contains("::") && !existing.has_self_receiver && sig.has_self_receiver {
                    continue;
                }
                // Caller-file declaration stubs must not clobber defining-module
                // codegen refresh (`emitted_rust_ref_params`, `&Vec` formals, etc.).
                if existing.emitted_rust_ref_params.is_some()
                    && sig.emitted_rust_ref_params.is_none()
                {
                    continue;
                }
                let codegen_refreshed = sig.emitted_rust_ref_params.is_some();
                if param_types_differ_ignoring_receiver(existing, sig) {
                    let stub_like = existing.param_types.is_empty() || sig.param_types.is_empty();
                    // String ↔ `&str` / `Reference(string)` is a codegen text-formal
                    // refinement (regression-049), not a cross-module type collision.
                    let text_formal_refinement =
                        Self::is_text_formal_type_refinement(existing, sig)
                            || Self::is_text_formal_type_refinement(sig, existing);
                    if !stub_like && !text_formal_refinement {
                        self.type_collision_keys.insert(name.clone());
                    }
                } else if existing.param_ownership != sig.param_ownership {
                    // Multipass library builds register declaration stubs (all-Owned)
                    // before body analysis converges to refined ownership. When the
                    // stub is later merged with the converged signature, the ownership
                    // difference is a refinement, NOT a genuine cross-module collision.
                    //
                    // Owned→Borrowed and Owned→MutBorrowed are always valid refinements:
                    // body analysis discovered the parameter's actual usage. Only flag
                    // as collision when there is a genuine Borrowed↔MutBorrowed conflict
                    // (one module reads, another writes the same param).
                    if !Self::is_ownership_refinement(existing, sig)
                        && !Self::is_ownership_refinement(sig, existing)
                    {
                        let ex_stub =
                            Self::is_likely_declaration_stub_with_nontrivial_params(existing);
                        let sig_stub = Self::is_likely_declaration_stub_with_nontrivial_params(sig);
                        if !ex_stub && !sig_stub {
                            self.ownership_collision_keys.insert(name.clone());
                        }
                    }
                }
                if !codegen_refreshed {
                    // Keep converged dependency / multi-pass ownership over per-file stubs.
                    if crate::codegen::rust::signature_promotion::signature_is_declaration_stub_like(sig)
                    && !crate::codegen::rust::signature_promotion::signature_is_declaration_stub_like(
                        existing,
                    )
                    && crate::codegen::rust::signature_promotion::prefer_converged_over_stub(
                        sig, existing,
                    )
                {
                    continue;
                }
                    // Cross-file: caller analysis re-registers `Type::method` with declaration
                    // `Owned` metadata after the defining module already converged borrows
                    // (e.g. squad.wj `Squad::new` → &str, then caller.wj merge overwrites).
                    //
                    // Guard: if sig introduces borrows where existing has Owned, sig is a
                    // body-analysis refinement — always insert it (don't skip).
                    let sig_refines_with_borrows =
                        sig.param_ownership.iter().enumerate().any(|(idx, o)| {
                            if sig.has_self_receiver && idx == 0 {
                                return false;
                            }
                            matches!(o, OwnershipMode::Borrowed | OwnershipMode::MutBorrowed)
                                && existing
                                    .param_ownership
                                    .get(idx)
                                    .is_some_and(|eo| matches!(eo, OwnershipMode::Owned))
                        });
                    // E0053: trait AST `string` is the call-site contract. Impl-body
                    // borrow "refinement" must not overwrite `Trait::method`.
                    if sig_refines_with_borrows && self.is_trait_method_key(name) {
                        continue;
                    }
                    if !sig_refines_with_borrows
                    && (crate::codegen::rust::signature_promotion::prefer_converged_over_stub(
                        sig, existing,
                    ) || crate::codegen::rust::signature_promotion::global_has_borrowed_text_over_local_owned_stub(
                        sig, existing,
                    ))
                    && !crate::codegen::rust::signature_promotion::body_borrow_must_not_replace_owned_formal_stub(
                        existing, sig,
                    )
                {
                    continue;
                }
                }
            }
            self.index_method_key(name);
            // Never let a bare-Owned stub replace stdlib/meta `&T` key contracts
            // (`HashMap::get(key: &K)` poisoned by `std/collections.wj` `key: K`).
            if let Some(existing) = self.get_signature(name) {
                if crate::codegen::rust::signature_promotion::existing_has_stronger_shared_ref_contract(
                    existing, sig,
                ) {
                    continue;
                }
                // only same-shape mixed incumbents may block an owned refresh.
                // Arity-bloated mixed bags (`new` with 6× MaterialPalette) must not win.
                if crate::codegen::rust::signature_promotion::defining_text_demotion_beats_owned_string_snapshot(
                    existing, sig,
                ) {
                    continue;
                }
                if crate::codegen::rust::signature_promotion::signature_param_shapes_compatible(
                    existing, sig,
                ) && crate::codegen::rust::signature_promotion::defining_mixed_owned_emission_beats(
                    existing, sig,
                ) && !crate::codegen::rust::signature_promotion::defining_text_demotion_beats_owned_string_snapshot(
                    sig, existing,
                ) {
                    continue;
                }
            }
            self.signatures.insert(name.clone(), sig.clone());
        }
        self.type_collision_keys
            .extend(other.type_collision_keys.iter().cloned());
        self.ownership_collision_keys
            .extend(other.ownership_collision_keys.iter().cloned());
        self.trait_method_keys
            .extend(other.trait_method_keys.iter().cloned());
        self.trait_impl_method_keys
            .extend(other.trait_impl_method_keys.iter().cloned());
        self.impl_method_traits.extend(
            other
                .impl_method_traits
                .iter()
                .map(|(k, v)| (k.clone(), v.clone())),
        );
        self.overloads.extend_from(&other.overloads);
        self.dependency.merge_from(&other.dependency);
        self.inherent_method_keys
            .extend(other.inherent_method_keys.iter().cloned());
        self.runtime_std_modules
            .extend(other.runtime_std_modules.iter().cloned());
        self.runtime_std_rust_stems
            .extend(other.runtime_std_rust_stems.clone());
        self.runtime_type_modules
            .extend(other.runtime_type_modules.clone());
        for (module, types) in &other.runtime_exported_types {
            let entry = self
                .runtime_exported_types
                .entry(module.clone())
                .or_default();
            for t in types {
                if !entry.contains(t) {
                    entry.push(t.clone());
                }
            }
        }
        for (ty, fields) in &other.runtime_type_fields {
            self.runtime_type_fields
                .entry(ty.clone())
                .or_insert_with(|| fields.clone());
        }
        self.runtime_non_copy_types
            .extend(other.runtime_non_copy_types.iter().cloned());
        self.runtime_non_clone_types
            .extend(other.runtime_non_clone_types.iter().cloned());
        self.taint_sanitizer_callees
            .extend(other.taint_sanitizer_callees.iter().cloned());
    }

    /// WJ `std/strings.wj` / stdlib_meta stubs last-write owned `string` over scanned
    /// runtime `AsRef<str>` / `&str` (e.g. `strings::len`). Restore the fallback
    /// borrow contract for `strings::*` keys so wrapper formals can demote.
    ///
    /// Also restores when multipass re-wraps the WJ stub as `Reference(String)` +
    /// Borrowed (P3.524): ownership no longer looks "weaker", but the haystack is
    /// still not runtime `Reference(str)` / AsRef — that forced adapter `find_char`
    /// to emit `text: &String` for `strings.substring(text, …)` in nested modules.
    pub fn restore_runtime_borrowed_strings_signatures(&mut self) {
        let Some(fallback) = self.global_fallback.clone() else {
            return;
        };
        let keys: Vec<String> = self
            .signatures
            .keys()
            .filter(|k| k.starts_with("strings::") || k.starts_with("std::strings::"))
            .cloned()
            .collect();
        for key in keys {
            let Some(fb) = fallback.get_signature(&key) else {
                continue;
            };
            let Some(local) = self.signatures.get(&key) else {
                continue;
            };
            if fb.param_ownership.len() != local.param_ownership.len() {
                continue;
            }
            let runtime_ownership_stronger = fb
                .param_ownership
                .iter()
                .zip(&local.param_ownership)
                .any(|(rt, loc)| {
                    matches!(rt, OwnershipMode::Borrowed | OwnershipMode::MutBorrowed)
                        && matches!(loc, OwnershipMode::Owned)
                });
            let runtime_str_ref_beats_string_ref = fb
                .param_types
                .iter()
                .zip(local.param_types.iter())
                .any(|(rt, loc)| {
                    crate::ir::formal_predicates::param_is_rust_str_ref(rt)
                        && (crate::ir::formal_predicates::param_is_rust_string_ref(loc)
                            || matches!(loc, Type::String)
                            || matches!(loc, Type::Custom(n) if n == "string" || n == "String"))
                });
            let runtime_emit_ref_beats_owned_or_string_ref =
                fb.emitted_rust_ref_params.as_ref().is_some_and(|flags| {
                    flags.iter().enumerate().any(|(i, &emits_ref)| {
                        if !emits_ref {
                            return false;
                        }
                        let loc_ty = local.param_types.get(i);
                        let loc_owned =
                            matches!(local.param_ownership.get(i), Some(OwnershipMode::Owned));
                        loc_owned
                            || loc_ty.is_some_and(|t| {
                                crate::ir::formal_predicates::param_is_rust_string_ref(t)
                                    || matches!(t, Type::String)
                                    || matches!(
                                        t,
                                        Type::Custom(n) if n == "string" || n == "String"
                                    )
                            })
                    })
                });
            if !runtime_ownership_stronger
                && !runtime_str_ref_beats_string_ref
                && !runtime_emit_ref_beats_owned_or_string_ref
            {
                continue;
            }
            let mut sig = fb.clone();
            sig.name = key.clone();
            self.add_function(key, sig);
        }
    }

    /// Check if a signature's ownership has changed compared to a reference registry.
    pub fn ownership_changed(old: &FunctionSignature, new: &FunctionSignature) -> bool {
        old.param_ownership != new.param_ownership
            || old.param_types != new.param_types
            || old.return_ownership != new.return_ownership
            || old.has_self_receiver != new.has_self_receiver
    }
}
