use super::*;

impl SignatureRegistry {
    /// The signature registered under exactly `key` (a declaration key from the registry's own key lists).
    pub fn signature_declared_at(&self, key: &str) -> Option<&FunctionSignature> {
        self.layers().find_map(|r| r.signatures.get(key))
    }

    pub fn get_signature(&self, name: &str) -> Option<&FunctionSignature> {
        if let Some(sig) = self.signatures.get(name) {
            return Some(sig);
        }
        self.global_fallback
            .as_ref()
            .and_then(|g| g.get_signature(name))
    }

    /// Check if a key exists in this registry's own `signatures` map (not the
    /// fallback chain).  Used by codegen to distinguish locally-registered
    /// signatures from those inherited through `global_fallback`.
    pub fn has_signature_locally(&self, name: &str) -> bool {
        self.signatures.contains_key(name)
    }

    /// Baseline signature from `global_fallback` when a local entry shadows it.
    /// Used for runtime-std auto-borrow: WJ `.wj` stubs declare owned formals while
    /// the scanned Rust runtime API takes `&T`.
    pub fn get_fallback_signature(&self, name: &str) -> Option<&FunctionSignature> {
        if !self.signatures.contains_key(name) {
            return None;
        }
        self.global_fallback
            .as_ref()
            .and_then(|g| g.get_signature(name))
    }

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

    /// Narrower check: only explicit ownership collision keys (from `add_function`
    /// Collect all extern function names from this registry and its global fallback.
    pub fn collect_all_extern_names(&self) -> std::collections::HashSet<String> {
        let mut names: std::collections::HashSet<String> = self
            .signatures
            .iter()
            .filter(|(_, sig)| sig.is_extern)
            .map(|(name, _)| name.rsplit("::").next().unwrap_or(name).to_string())
            .collect();
        if let Some(ref fallback) = self.global_fallback {
            names.extend(
                fallback
                    .signatures
                    .iter()
                    .filter(|(_, sig)| sig.is_extern)
                    .map(|(name, _)| name.rsplit("::").next().unwrap_or(name).to_string()),
            );
        }
        names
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

    /// Every local signature in key order (never hash order).
    pub fn all_signatures(&self) -> impl Iterator<Item = (&String, &FunctionSignature)> {
        let mut all: Vec<_> = self.signatures.iter().collect();
        all.sort_by(|a, b| a.0.cmp(b.0));
        all.into_iter()
    }

    /// Local signatures plus global fallback entries not shadowed locally.
    /// Used by call resolution step 5c on layered registries so module-qualified
    /// keys like `quick_start::voxel_scene::VoxelScene::new` remain visible.
    /// Local signatures plus all fallback-chain entries not shadowed locally.
    /// Nested `layered` registries (file → crate → stdlib) must be fully visible
    /// so suffix consensus sees `HashMap::remove` / `Vec::push`.
    pub fn all_signatures_for_suffix_search(
        &self,
    ) -> impl Iterator<Item = (&String, &FunctionSignature)> {
        let mut out = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut current = Some(self);
        while let Some(reg) = current {
            for (k, v) in &reg.signatures {
                if seen.insert(k.as_str()) {
                    out.push((k, v));
                }
            }
            current = reg.global_fallback.as_deref();
        }
        // Deterministic order (method_index is a HashMap).
        out.sort_by(|a, b| a.0.cmp(b.0));
        out.into_iter()
    }

    /// Look up a method by name, trying exact match first then falling back to
    /// a qualified name ending with `::name`.
    ///
    /// This is the canonical lookup most call sites should use instead of
    /// `get_signature(m).or_else(|| find_signature_ending_with(m))`.
    pub fn lookup_method(&self, name: &str) -> Option<&FunctionSignature> {
        // Homonyms (`a::show` vs `b::show`, `Vec::insert` vs `HashMap::insert`) are ambiguous: no guess.
        self.get_signature(name)
            .or_else(|| self.find_unique_signature_ending_with(name))
    }

    /// Fallback lookup: find a signature whose key ends with `::name`.
    /// Uses the method index for O(1) lookup instead of scanning all entries.
    ///
    /// Prefer [`Self::find_unique_signature_ending_with`] when the result drives
    /// ownership/storage decisions — the first hit among homonyms is unsafe.
    pub fn find_signature_ending_with(&self, suffix: &str) -> Option<&FunctionSignature> {
        // Deterministic among homonyms: the smallest qualified key (never insertion/hash order).
        let first = self
            .method_index
            .get(suffix)
            .and_then(|keys| {
                keys.iter()
                    .filter(|k| self.signatures.contains_key(*k))
                    .min()
            })
            .and_then(|k| self.signatures.get(k));
        first.or_else(|| {
            self.global_fallback
                .as_ref()
                .and_then(|g| g.find_signature_ending_with(suffix))
        })
    }

    /// All registered qualified keys for a bare method name (e.g. `push` → `Vec::push`, …).
    pub fn method_keys_for(&self, method: &str) -> Option<&[String]> {
        self.method_index
            .get(method)
            .map(|v| v.as_slice())
            .or_else(|| {
                self.global_fallback
                    .as_ref()
                    .and_then(|g| g.method_keys_for(method))
            })
    }

    /// `(key, sig)` for every signature whose key ends with `::{method}`, walking the
    /// global-fallback chain and deduplicating like [`Self::all_signatures_for_suffix_search`].
    ///
    /// Uses the method index at each registry layer — O(matching keys), not O(registry size).
    pub fn signatures_for_method_name(
        &self,
        method: &str,
    ) -> impl Iterator<Item = (&str, &FunctionSignature)> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        let mut current = Some(self);
        while let Some(reg) = current {
            if let Some(keys) = reg.method_index.get(method) {
                for key in keys {
                    if seen.insert(key.as_str()) {
                        if let Some(sig) = reg.signatures.get(key) {
                            out.push((key.as_str(), sig));
                        }
                    }
                }
            }
            current = reg.global_fallback.as_deref();
        }
        out.into_iter()
    }

    /// `(key, sig)` for signatures whose qualified key ends with `suffix` (e.g. `::Vec::push`),
    /// using the method index on the trailing name segment — not a full registry scan.
    pub fn signatures_matching_suffix(
        &self,
        suffix: &str,
    ) -> impl Iterator<Item = (&str, &FunctionSignature)> {
        let method = suffix
            .rsplit("::")
            .next()
            .unwrap_or(suffix)
            .trim_start_matches(':');
        let mut out = Vec::new();
        for (key, sig) in self.signatures_for_method_name(method) {
            if key.ends_with(suffix) {
                out.push((key, sig));
            }
        }
        out.into_iter()
    }

    /// Registry keys that may correspond to a call-site callee name (exact, qualified
    /// suffix, or simple-name homonyms). Uses [`Self::method_keys_for`] /
    /// [`Self::signatures_matching_suffix`] — O(matching keys), not O(registry size).
    pub fn callee_lookup_keys(&self, callee_name: &str) -> Vec<String> {
        let mut seen = HashSet::new();
        let mut keys = Vec::new();
        let mut push = |k: String| {
            if seen.insert(k.clone()) {
                keys.push(k);
            }
        };

        if self.get_signature(callee_name).is_some() {
            push(callee_name.to_string());
        }

        let qualified_suffix = format!("::{callee_name}");
        for (key, _) in self.signatures_matching_suffix(&qualified_suffix) {
            push(key.to_string());
        }

        if callee_name.contains("::") {
            for (key, _) in self.signatures_matching_suffix(callee_name) {
                push(key.to_string());
            }
        } else if let Some(method_keys) = self.method_keys_for(callee_name) {
            for key in method_keys {
                if self.get_signature(key).is_some() {
                    push(key.clone());
                }
            }
        }

        keys.sort();
        keys
    }

    /// `(key, sig)` for signatures whose qualified key starts with `receiver::`.
    ///
    /// Scans method-index buckets (unique method names), not the full signature map.
    pub fn signatures_for_receiver_prefix(
        &self,
        receiver_prefix: &str,
    ) -> impl Iterator<Item = (&str, &FunctionSignature)> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        let mut current = Some(self);
        while let Some(reg) = current {
            for keys in reg.method_index.values() {
                for key in keys {
                    if !key.starts_with(receiver_prefix) {
                        continue;
                    }
                    if seen.insert(key.as_str()) {
                        if let Some(sig) = reg.signatures.get(key) {
                            out.push((key.as_str(), sig));
                        }
                    }
                }
            }
            current = reg.global_fallback.as_deref();
        }
        out.into_iter()
    }

    /// The one `{Type}::{suffix}` a bare method name (no receiver type) can name, or `None` when it is ambiguous: the
    /// nearest layer that registers the name must hold exactly one key, and no layer may hold the method on a builtin
    /// value type (`Vec`, `String`, maps, `Option`...). A receiver whose type is not inferred yet may be one of those
    /// (`let mut seen = Vec::new()`), so a user `Column::contains` or `CallStack::push` never answers for
    /// `Vec::contains` / `Vec::push`, wherever the std homonym sits. Runtime module types (`Timer::reset`) do not veto.
    pub fn find_unique_signature_ending_with(&self, suffix: &str) -> Option<&FunctionSignature> {
        let nearest = self.layers().find_map(|reg| {
            reg.method_index
                .get(suffix)
                .filter(|k| !k.is_empty())
                .map(|k| (reg, k))
        });
        let (reg, keys) = nearest?;
        let [only] = keys.as_slice() else { return None };
        let builtin_homonym = self
            .signatures_for_method_name(suffix)
            .any(|(key, _)| key != only && identity::key_is_builtin_type_method(key));
        if builtin_homonym {
            return None;
        }
        reg.signatures.get(only)
    }

    /// Find a signature matching the simple name with a specific argument count.
    /// Uses the method index for fast qualified-name lookup.
    ///
    /// When multiple distinct receivers share the same simple name + arg count
    /// (`Vec::insert` / `HashMap::insert` / `VecDeque::insert`), returns `None`
    /// so callers must resolve with a receiver type — never an arbitrary homonym.
    pub fn find_signature_by_name_and_arg_count(
        &self,
        name: &str,
        arg_count: usize,
    ) -> Option<&FunctionSignature> {
        self.find_signature_by_name_and_arg_count_in(name, arg_count, true)
    }

    /// Like [`Self::find_signature_by_name_and_arg_count`] over this registry's own entries only: no
    /// runtime/stdlib fallback layer. A call with no known receiver type must not take its formals from an
    /// unrelated std type that happens to share the method name (`tx.send(n)` is not `WebSocket::send`).
    pub fn find_own_signature_by_name_and_arg_count(
        &self,
        name: &str,
        arg_count: usize,
    ) -> Option<&FunctionSignature> {
        self.find_signature_by_name_and_arg_count_in(name, arg_count, false)
    }

    pub(super) fn find_signature_by_name_and_arg_count_in(
        &self,
        name: &str,
        arg_count: usize,
        with_fallback: bool,
    ) -> Option<&FunctionSignature> {
        let direct = if with_fallback {
            self.get_signature(name)
        } else {
            self.signatures.get(name)
        };
        if let Some(sig) = direct {
            let sig_args = if sig.has_self_receiver {
                sig.param_ownership.len().saturating_sub(1)
            } else {
                sig.param_ownership.len()
            };
            if sig_args == arg_count {
                return Some(sig);
            }
        }
        if let Some(keys) = self.method_index.get(name) {
            let mut matches: Vec<&FunctionSignature> = Vec::new();
            for key in keys {
                if let Some(sig) = self.signatures.get(key) {
                    let sig_args = if sig.has_self_receiver {
                        sig.param_ownership.len().saturating_sub(1)
                    } else {
                        sig.param_ownership.len()
                    };
                    if sig_args == arg_count {
                        matches.push(sig);
                    }
                }
            }
            if matches.len() == 1 {
                return Some(matches[0]);
            }
            if matches.len() > 1 {
                return None;
            }
        }
        if !with_fallback {
            return None;
        }
        self.global_fallback
            .as_ref()
            .and_then(|g| g.find_signature_by_name_and_arg_count(name, arg_count))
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

    pub(super) fn sig_user_arg_count(sig: &FunctionSignature) -> usize {
        crate::codegen::rust::call_signature_resolution::effective_user_arg_count(sig)
    }

    /// Resolve `TypeName::method` for call-site borrow coercion when homonyms exist.
    pub fn find_method_on_receiver_type(
        &self,
        type_name: &str,
        method: &str,
        arg_count: usize,
    ) -> Option<&FunctionSignature> {
        let qualified = format!("{type_name}::{method}");
        if let Some(sig) = self.get_signature(&qualified) {
            if Self::sig_user_arg_count(sig) == arg_count {
                return Some(sig);
            }
        }
        for candidate in
            crate::codegen::rust::stdlib_method_traits::stdlib_receiver_lookup_candidates(type_name)
        {
            if candidate == type_name {
                continue;
            }
            let alt = format!("{candidate}::{method}");
            if let Some(sig) = self.get_signature(&alt) {
                if Self::sig_user_arg_count(sig) == arg_count {
                    return Some(sig);
                }
            }
        }
        if let Some(keys) = self.method_index.get(method) {
            for key in keys {
                if !key.ends_with(&format!("::{method}")) || !key.contains(type_name) {
                    continue;
                }
                if let Some(sig) = self.signatures.get(key) {
                    if Self::sig_user_arg_count(sig) == arg_count {
                        return Some(sig);
                    }
                }
            }
        }
        self.global_fallback
            .as_ref()
            .and_then(|g| g.find_method_on_receiver_type(type_name, method, arg_count))
    }

    /// Register module-qualified aliases for all signatures in `source`.
    /// For each unqualified name, registers `file_stem::name` and optionally
    /// `module_path::name` to support cross-file lookups.
    pub fn register_module_aliases(
        &mut self,
        source: &SignatureRegistry,
        file_stem: &str,
        module_path: &str,
    ) {
        let flags = source.trait_key_flags_of_own_signatures();
        self.register_module_aliases_with_trait_flags(source, &flags, file_stem, module_path);
    }

    /// True when `aliased` is a `strings::*` key whose existing/fallback contract is
    /// runtime AsRef/`&str` and `incoming` is a weaker WJ owned / `&String` stub.
    pub(super) fn runtime_strings_alias_would_clobber(
        &self,
        aliased: &str,
        incoming: &FunctionSignature,
    ) -> bool {
        if !(aliased.starts_with("strings::") || aliased.starts_with("std::strings::")) {
            return false;
        }
        let Some(existing) = self.get_signature(aliased) else {
            return false;
        };
        let existing_is_runtime_str = existing
            .param_types
            .iter()
            .any(crate::ir::formal_predicates::param_is_rust_str_ref)
            || existing
                .emitted_rust_ref_params
                .as_ref()
                .is_some_and(|f| f.iter().any(|&b| b));
        if !existing_is_runtime_str {
            return false;
        }
        let incoming_weaker = incoming.param_types.iter().any(|t| {
            crate::ir::formal_predicates::param_is_rust_string_ref(t)
                || matches!(t, Type::String)
                || matches!(t, Type::Custom(n) if n == "string" || n == "String")
        }) || incoming
            .param_ownership
            .iter()
            .any(|o| matches!(o, OwnershipMode::Owned));
        incoming_weaker
            && !incoming
                .param_types
                .iter()
                .any(crate::ir::formal_predicates::param_is_rust_str_ref)
    }

    /// Register `crate_key::fn` aliases for every bare free-function signature.
    ///
    /// External crate metadata stores bare keys (`circuit_delta_from_edge_inserts`);
    /// call sites may use `graph_circuit::circuit_delta_from_edge_inserts`. Aliasing
    /// keeps IR fail-closed exact-key lookup working without hardcoding API names
    pub fn register_crate_prefix_aliases(&mut self, crate_key: &str) {
        if crate_key.is_empty() || crate_key.contains("::") {
            return;
        }
        let bare: Vec<(String, FunctionSignature)> = self
            .signatures
            .iter()
            .filter(|(name, _)| !name.contains("::"))
            .map(|(name, sig)| (name.clone(), sig.clone()))
            .collect();
        for (name, sig) in bare {
            let qualified = format!("{crate_key}::{name}");
            if !self.signatures.contains_key(&qualified) {
                self.add_function(qualified, sig);
            }
        }
    }
}
