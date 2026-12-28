//! Queries over trait method keys.

use super::*;

impl SignatureRegistry {
    /// Returns true if the given key was registered from a trait definition.
    pub fn is_trait_method_key(&self, key: &str) -> bool {
        if self.trait_method_key_matches_local(key) {
            return true;
        }
        self.global_fallback
            .as_ref()
            .is_some_and(|g| g.is_trait_method_key(key))
    }

    pub(super) fn trait_method_key_matches_local(&self, key: &str) -> bool {
        if self.trait_method_keys.contains(key) {
            return true;
        }
        // `ports::CredentialAuthenticator::authenticate` matches recorded
        // `CredentialAuthenticator::authenticate`.
        if let Some((parent, method)) = key.rsplit_once("::") {
            if parent.contains("::") {
                if let Some(trait_name) = parent.rsplit("::").next() {
                    let short = format!("{trait_name}::{method}");
                    if self.trait_method_keys.contains(&short) {
                        return true;
                    }
                }
            }
        }
        false
    }

    /// The trait-definition keys (this layer and the layers under it) that name `method`: the key itself or
    /// any `…::method`, in key order, deduplicated across layers. Lookups never copy or sort every trait
    /// key (that per-call copy made codegen quadratic in library size).
    pub fn trait_method_keys_for_method(&self, method: &str) -> Vec<String> {
        let suffix = format!("::{method}");
        let mut found: std::collections::BTreeSet<&String> = std::collections::BTreeSet::new();
        for reg in self.layers() {
            if method.contains("::") {
                found.extend(
                    reg.trait_method_keys
                        .keys_matching(|tk| tk.as_str() == method || tk.ends_with(&suffix)),
                );
            } else {
                // A key names `method` exactly when its last path segment is `method`.
                found.extend(reg.trait_method_keys.named(method));
            }
        }
        found.into_iter().cloned().collect()
    }
}
