use super::*;

impl SignatureRegistry {
    pub(super) fn load_stdlib_meta(registry: &mut Self) {
        // Only the embedded `stdlib_meta/` files, read from the binary (no directory, no project `.wj-cache/`):
        // test fixtures like `MyRenderer::render` must not poison unqualified consensus
        // (`method_mutates_receiver("render")` -> true).
        for (rel, bytes) in crate::embedded_assets::files(crate::embedded_assets::Asset::StdlibMeta)
        {
            if rel.ends_with(".wj.meta") {
                crate::metadata::merge_wj_meta_bytes(bytes, registry);
            }
        }
        Self::register_wj_runtime_name_aliases(registry);
    }

    /// WJ std stubs whose exported name differs from the scanned runtime Rust fn.
    pub(super) fn register_wj_runtime_name_aliases(registry: &mut SignatureRegistry) {
        let aliases = [
            ("random::range", "random::int_range"),
            ("DirEntry::name", "DirEntry::file_name"),
        ];
        let pending: Vec<(&str, &str)> = aliases
            .iter()
            .copied()
            .filter(|(wj_name, _)| !registry.signatures.contains_key(*wj_name))
            .collect();
        if pending.is_empty() {
            return;
        }
        let Some(fallback) = registry.global_fallback.clone() else {
            return;
        };
        let mut to_add = Vec::new();
        for (wj_name, rt_name) in pending {
            let Some(mut alias) = fallback.get_signature(rt_name).cloned() else {
                continue;
            };
            alias.name = wj_name.to_string();
            to_add.push((wj_name.to_string(), alias));
        }
        for (name, sig) in to_add {
            registry.add_function(name, sig);
        }
    }

    pub fn add_function(&mut self, name: String, sig: FunctionSignature) {
        if let Some(existing) = self.signatures.get(&name) {
            // `http::post` (module path) vs `Router::post` (Type::method): free functions
            // win under lowercase module keys. Self methods keep `Type::method` only.
            let module_path_key = name.contains("::")
                && !crate::codegen::rust::call_signature_resolution::is_type_qualified_associated_call(
                    &name,
                );
            if module_path_key && !existing.has_self_receiver && sig.has_self_receiver {
                return;
            }
            // Bare-name free formals must not be overwritten by inherent methods
            // (`dispatch` vs `AuthApp::dispatch` MutBorrowed self → P3.532).
            if !name.contains("::") && !existing.has_self_receiver && sig.has_self_receiver {
                return;
            }
            if param_types_differ_ignoring_receiver(existing, &sig) {
                // Empty-param runtime/stdlib stubs (e.g. `Config::new()`) are
                // intentionally shadowed by user-defined constructors — not
                // ambiguous collisions.
                let stub_like = existing.param_types.is_empty() || sig.param_types.is_empty();
                // Same-function codegen refresh: wrapping `T` ↔ `Reference(T)` /
                // `MutableReference(T)` is ownership demotion, not a namespace
                // collision. Marking `check` / `process` as type collisions here
                // strips call-site `&` for demoted formals (bug_e0308).
                let ownership_refinement = existing.param_types.len() == sig.param_types.len()
                    && existing
                        .param_types
                        .iter()
                        .zip(sig.param_types.iter())
                        .all(|(a, b)| param_types_are_ownership_refinement(a, b));
                if !stub_like && !ownership_refinement {
                    self.type_collision_keys.insert(name.clone());
                    self.overloads.record_collision(&name, existing, &sig);
                } else if ownership_refinement {
                    // Prior Owned→Reference refresh may have flagged this key; clear it.
                    self.type_collision_keys.remove(&name);
                }
            }
            // Note: ownership changes within a single registry (same file/pass)
            // are multipass refinements (Owned→Borrowed), NOT genuine collisions
            // between different modules. Only `merge()` flags cross-registry
            // ownership collisions.
            if name.contains("::") && existing.has_self_receiver && !sig.has_self_receiver {
                if module_path_key {
                    // Free function replaces a Self method wrongly stored under module::.
                } else {
                    // Declaration stubs may incorrectly include synthetic `self`; direct impl
                    // static methods must be able to replace them for Self:: call-site lowering.
                    let existing_is_declaration_stub = existing
                        .param_ownership
                        .iter()
                        .all(|o| matches!(o, OwnershipMode::Owned))
                        && !existing
                            .param_types
                            .iter()
                            .any(|t| matches!(t, Type::Reference(_) | Type::MutableReference(_)));
                    if !existing_is_declaration_stub {
                        return;
                    }
                }
            }
        }
        self.overloads.note(&name, &sig);
        self.index_method_key(&name);
        self.signatures.insert(name, sig);
    }

    /// INTR-009: is `name` a user-defined (non-extern) function that is not also a stdlib one? Such a function
    /// shadows an intrinsic of the same name.
    pub fn is_user_fn_shadowing_stdlib(&self, name: &str) -> bool {
        self.get_signature(name).is_some_and(|sig| !sig.is_extern)
            && Self::stdlib().get_signature(name).is_none()
    }

    /// Drop the read-through to the shared global registry, keeping only this layer. A registry kept
    /// after its global has moved on must not pin the old global alive (one library-wide copy per file).
    pub fn detach_shared_layers(&mut self) {
        self.global_fallback = None;
    }

    /// This registry, then each layer of its fallback chain.
    pub(super) fn layers(&self) -> impl Iterator<Item = &SignatureRegistry> {
        std::iter::successors(Some(self), |reg| reg.global_fallback.as_deref())
    }
}
