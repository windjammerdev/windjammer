//! Collision queries: where registered signatures disagree on parameter types or ownership.

use super::*;

impl SignatureRegistry {
    /// Check if a signature key has been registered with conflicting param types
    /// from different modules (namespace collision).
    pub fn has_collision(&self, name: &str) -> bool {
        if self.type_collision_keys.contains(name) || self.ownership_collision_keys.contains(name) {
            return true;
        }
        if self.has_method_name_collision(name) {
            return true;
        }
        self.global_fallback
            .as_ref()
            .is_some_and(|g| g.has_collision(name))
    }

    /// or `merge` detecting different `param_ownership`). Does NOT check
    /// `has_method_name_collision`, avoiding false positives on common method names.
    pub fn has_explicit_ownership_collision(&self, name: &str) -> bool {
        if self.ownership_collision_keys.contains(name) {
            return true;
        }
        self.global_fallback
            .as_ref()
            .is_some_and(|g| g.has_explicit_ownership_collision(name))
    }

    /// True when multiple qualified methods share this suffix (e.g. `new`) with
    /// incompatible param types — used for unqualified calls like `Emitter::new`.
    pub fn has_method_name_collision(&self, method: &str) -> bool {
        self.has_method_name_collision_for_type(None, method)
    }

    /// Whether int→float auto-cast should be skipped for safety.
    ///
    /// Skips when the exact qualified key has a param-type collision, or when
    /// multiple implementations of `method` on the same (or unknown) type disagree
    /// on parameter types.
    pub fn should_skip_int_to_float_auto_cast(
        &self,
        type_name: Option<&str>,
        method: &str,
        qualified_key: Option<&str>,
    ) -> bool {
        if qualified_key.is_some_and(|k| self.type_collision_keys.contains(k)) {
            return true;
        }
        // Same-key overwrites (`Emitter::new` from two modules) leave only one
        // surviving signature in `signatures`, but still flag type_collision_keys.
        if let Some(tn) = type_name {
            let key = format!("{tn}::{method}");
            if self.type_collision_keys.contains(&key) {
                return true;
            }
        }
        if self.has_method_name_collision_for_type(type_name, method) {
            return true;
        }
        self.global_fallback
            .as_ref()
            .is_some_and(|g| g.should_skip_int_to_float_auto_cast(type_name, method, qualified_key))
    }

    /// Like [`has_method_name_collision`] but only considers signatures whose key
    /// contains `type_name` (e.g. `Emitter` for `Emitter::new` calls).
    pub fn has_method_name_collision_for_type(
        &self,
        type_name: Option<&str>,
        method: &str,
    ) -> bool {
        // Same-key type collisions (two modules define `Emitter::new` differently)
        // overwrite `signatures` so method_index duplicate keys compare equal —
        // consult type_collision_keys first.
        if let Some(tn) = type_name {
            let key = format!("{tn}::{method}");
            if self.type_collision_keys.contains(&key) {
                return true;
            }
        }
        let Some(keys) = self.method_index.get(method) else {
            return self
                .global_fallback
                .as_ref()
                .is_some_and(|g| g.has_method_name_collision_for_type(type_name, method));
        };
        let filtered: Vec<&String> = if let Some(tn) = type_name {
            // Patterns built once, not per key (this bucket holds every type's `method`).
            let (suffix, exact, segment) = (
                format!("::{method}"),
                format!("{tn}::{method}"),
                format!("::{tn}::"),
            );
            keys.iter()
                .filter(|k| k.ends_with(&suffix) && (k.as_str() == exact || k.contains(&segment)))
                .collect()
        } else {
            keys.iter().collect()
        };
        if filtered.len() >= 2 {
            let mut first: Option<&FunctionSignature> = None;
            for key in filtered {
                if let Some(sig) = self.signatures.get(key) {
                    if let Some(f) = first {
                        if f.param_types != sig.param_types
                            || f.param_ownership != sig.param_ownership
                        {
                            return true;
                        }
                    } else {
                        first = Some(sig);
                    }
                }
            }
        }
        self.global_fallback
            .as_ref()
            .is_some_and(|g| g.has_method_name_collision_for_type(type_name, method))
    }

    /// True when multiple `*::{method}` entries share `arg_count` but disagree on the
    /// first user-arg ownership (`Owned` vs `Borrowed`). Suffix-resolving without a
    /// receiver type would pick an arbitrary homonym (e.g. `Vec::remove` vs `HashMap::remove`).
    pub fn suffix_has_conflicting_first_arg_ownership(
        &self,
        method: &str,
        arg_count: usize,
    ) -> bool {
        let mut seen: Vec<OwnershipMode> = Vec::new();
        for (_key, sig) in self.signatures_for_method_name(method) {
            let user_args = if sig.has_self_receiver {
                sig.param_ownership.len().saturating_sub(1)
            } else {
                sig.param_ownership.len()
            };
            if user_args != arg_count {
                continue;
            }
            let first_user = if sig.has_self_receiver { 1 } else { 0 };
            if let Some(&own) = sig.param_ownership.get(first_user) {
                if !seen.contains(&own) {
                    seen.push(own);
                }
            }
        }
        seen.len() > 1
    }

    /// INTR-009: is `name` a user-defined (non-extern) function that is not also a stdlib one? Such a function
    /// shadows an intrinsic of the same name.
    pub fn is_user_fn_shadowing_stdlib(&self, name: &str) -> bool {
        self.get_signature(name).is_some_and(|sig| !sig.is_extern)
            && Self::stdlib().get_signature(name).is_none()
    }
}
