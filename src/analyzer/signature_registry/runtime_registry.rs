use super::*;

impl SignatureRegistry {
    /// Record a runtime `.rs` file stem used for `use windjammer_runtime::{stem}`.
    pub fn register_runtime_file_stem(&mut self, rust_stem: &str) {
        self.register_runtime_std_module(rust_stem);
        self.insert_runtime_rust_stem(rust_stem, rust_stem);
        if let Some(short) = runtime_std::declared_wj_name(rust_stem) {
            self.insert_runtime_rust_stem(short, rust_stem);
        }
    }

    pub(super) fn insert_runtime_rust_stem(&mut self, wj_name: &str, rust_stem: &str) {
        if let Some(existing) = self.runtime_std_rust_stems.get(wj_name) {
            let existing_nested = existing.contains("::");
            let new_nested = rust_stem.contains("::");
            // Crate-root stems (`process.rs`) win over nested platform paths
            // (`platform::native::process`). Nested still wins when no crate-root exists (`net`).
            if !existing_nested && new_nested {
                return;
            }
            if existing_nested && !new_nested {
                // replace with crate-root
            } else if existing.len() >= rust_stem.len() {
                return;
            }
        }
        self.runtime_std_rust_stems
            .insert(wj_name.to_string(), rust_stem.to_string());
    }

    /// Record `impl Type` from a runtime module file (`Connection` in `db.rs` → `db`).
    ///
    /// Crate-root modules (`http`) win over nested platform paths (`platform::native::net`)
    /// for the global type→module map so `Request`/`HttpMethod` stay on `http` when both
    /// define the same type name. Nested modules still record exports for import-driven FQ.
    pub fn register_runtime_type_module(&mut self, type_name: &str, module: &str) {
        let wj = runtime_std::declared_wj_name(module).unwrap_or(module);
        if type_name.is_empty() || wj.is_empty() {
            return;
        }
        let new_nested = wj.contains("::");
        let keep_existing = match self.runtime_type_modules.get(type_name) {
            Some(existing) => {
                let existing_nested = existing.contains("::");
                if !existing_nested && new_nested {
                    true // crate-root already owns the name
                } else if existing_nested && !new_nested {
                    false // crate-root replaces nested
                } else {
                    true // keep first registration
                }
            }
            None => false,
        };
        if !keep_existing {
            self.runtime_type_modules
                .insert(type_name.to_string(), wj.to_string());
        }
        self.register_runtime_std_module(module);
        self.register_runtime_exported_type(module, type_name);
    }

    /// Map a WJ `std::{name}` to a nested runtime stem (`net` → `platform::native::net`).
    pub fn register_runtime_stem_alias(&mut self, wj_name: &str, rust_stem: &str) {
        if wj_name.is_empty() || rust_stem.is_empty() {
            return;
        }
        self.register_runtime_std_module(wj_name);
        self.insert_runtime_rust_stem(wj_name, rust_stem);
    }

    /// Record a public type (`pub struct` / `pub enum` / `pub use …::T`) on a runtime module.
    pub fn register_runtime_exported_type(&mut self, module: &str, type_name: &str) {
        let wj = runtime_std::declared_wj_name(module).unwrap_or(module);
        if type_name.is_empty() || wj.is_empty() {
            return;
        }
        if !type_name
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_uppercase())
        {
            return;
        }
        let keys = [wj.to_string(), module.to_string()];
        // Nested stems keep exports under the full path (`platform::native::net`).
        // Do NOT also key under the leaf (`net`/`fs`) — that pollutes crate-root
        // modules (`fs::FileEntry` from platform::native::fs while rust import is `fs`).
        for key in keys {
            let entry = self.runtime_exported_types.entry(key).or_default();
            if !entry.iter().any(|t| t == type_name) {
                entry.push(type_name.to_string());
            }
        }
    }

    /// Runtime rust file stem for a WJ `std::module` (`csv` → `csv_mod`).
    pub fn runtime_rust_stem(&self, wj_name: &str) -> Option<&str> {
        if let Some(s) = self.runtime_std_rust_stems.get(wj_name) {
            return Some(s.as_str());
        }
        self.global_fallback
            .as_ref()
            .and_then(|g| g.runtime_rust_stem(wj_name))
    }

    /// True when `name` is a scanned WJ runtime std module (not a user module).
    pub fn has_runtime_std_module(&self, name: &str) -> bool {
        if self.runtime_std_modules.contains(name) {
            return true;
        }
        self.global_fallback
            .as_ref()
            .is_some_and(|g| g.has_runtime_std_module(name))
    }

    /// Runtime module for a scanned impl type (`Connection` → `db`).
    pub fn runtime_module_for_type(&self, type_name: &str) -> Option<&str> {
        let base = type_name.rsplit("::").next().unwrap_or(type_name);
        if let Some(m) = self.runtime_type_modules.get(base) {
            return Some(m.as_str());
        }
        self.global_fallback
            .as_ref()
            .and_then(|g| g.runtime_module_for_type(type_name))
    }

    /// Resolve WJ std stub name → runtime Rust fn segment, checking local registry,
    /// optional global multipass registry, then the process-wide stdlib snapshot.
    pub fn resolve_runtime_emit_method_name_chain(
        wj_qualified: &str,
        local: &Self,
        global: Option<&Self>,
    ) -> Option<String> {
        local
            .resolve_runtime_emit_method_name(wj_qualified)
            .or_else(|| global.and_then(|g| g.resolve_runtime_emit_method_name(wj_qualified)))
            .or_else(|| Self::stdlib().resolve_runtime_emit_method_name(wj_qualified))
    }

    /// Resolve emit alias from method name alone when exactly one stdlib type maps
    /// unambiguously (e.g. `DirEntry::name` → `file_name`).
    pub fn resolve_runtime_emit_method_name_unambiguous(
        wj_method: &str,
        local: &Self,
        global: Option<&Self>,
    ) -> Option<String> {
        let suffix = format!("::{wj_method}");
        let mut emit_names = Vec::new();
        for key in Self::stdlib().signatures.keys() {
            if key.ends_with(&suffix) && key.contains("::") {
                if let Some(emit) = Self::resolve_runtime_emit_method_name_chain(key, local, global)
                {
                    emit_names.push(emit);
                }
            }
        }
        emit_names.sort();
        emit_names.dedup();
        if emit_names.len() == 1 {
            emit_names.into_iter().next()
        } else {
            None
        }
    }

    /// When a WJ std stub (`random::range`) shadows a differently-named runtime fn
    /// (`random::int_range`), return the runtime Rust method segment for codegen.
    pub fn resolve_runtime_emit_method_name(&self, wj_qualified: &str) -> Option<String> {
        if !self.signatures.contains_key(wj_qualified) {
            return None;
        }
        if self
            .global_fallback
            .as_ref()
            .is_some_and(|g| g.get_signature(wj_qualified).is_some())
        {
            return None;
        }
        let parts: Vec<&str> = wj_qualified.split("::").collect();
        let (match_module, wj_method) = match parts.as_slice() {
            [module, ty, method] if self.has_runtime_std_module(module) => (*ty, *method),
            [head, method] if self.has_runtime_std_module(head) => (*head, *method),
            [ty, method] if self.runtime_module_for_type(ty).is_some() => (*ty, *method),
            _ => return None,
        };
        let wj_sig = self.get_signature(wj_qualified)?;
        let fallback = self.global_fallback.as_ref()?;
        let mut hits: Vec<String> = Vec::new();
        for (key, sig) in &fallback.signatures {
            let Some((rt_module, rt_method)) = key.rsplit_once("::") else {
                continue;
            };
            if rt_module != match_module || rt_method == wj_method {
                continue;
            }
            if wj_sig.has_self_receiver {
                if !sig.has_self_receiver
                    || wj_sig.param_types.len() != sig.param_types.len()
                    || !Self::wj_runtime_return_compatible(&wj_sig.return_type, &sig.return_type)
                {
                    continue;
                }
                let renamed_runtime_method = rt_method != wj_method
                    && rt_method.ends_with(wj_method)
                    && rt_method
                        .as_bytes()
                        .get(
                            rt_method
                                .len()
                                .wrapping_sub(wj_method.len())
                                .saturating_sub(1),
                        )
                        .is_some_and(|&b| b == b'_');
                if rt_method != wj_method && !renamed_runtime_method {
                    continue;
                }
                let wj_args = wj_sig.param_types.get(1..).unwrap_or(&[]);
                let rt_args = sig.param_types.get(1..).unwrap_or(&[]);
                if Self::wj_runtime_param_lists_compatible(wj_args, rt_args) {
                    hits.push(rt_method.to_string());
                }
                continue;
            }
            if sig.has_self_receiver {
                continue;
            }
            if sig.param_types.len() == wj_sig.param_types.len()
                && rt_method.ends_with(wj_method)
                && Self::wj_runtime_param_lists_compatible(&wj_sig.param_types, &sig.param_types)
            {
                hits.push(rt_method.to_string());
            }
        }
        if hits.len() == 1 {
            Some(hits.remove(0))
        } else {
            None
        }
    }

    pub(super) fn wj_runtime_return_compatible(wj: &Option<Type>, rt: &Option<Type>) -> bool {
        match (wj.as_ref(), rt.as_ref()) {
            (None, None) => true,
            (Some(a), Some(b)) => {
                fn peel(t: &Type) -> Type {
                    match t {
                        Type::Reference(inner) | Type::MutableReference(inner) => (**inner).clone(),
                        other => other.clone(),
                    }
                }
                let a = peel(a);
                let b = peel(b);
                a == b
                    || (matches!(a, Type::String) && matches!(b, Type::String))
                    || (matches!(a, Type::Custom(n) if n.as_str() == "string" || n == "String")
                        && matches!(b, Type::Custom(m) if m.as_str() == "string" || m == "String"))
            }
            _ => false,
        }
    }

    pub(super) fn wj_runtime_param_lists_compatible(wj: &[Type], rt: &[Type]) -> bool {
        fn peel(t: &Type) -> Type {
            match t {
                Type::Reference(inner) | Type::MutableReference(inner) => (**inner).clone(),
                other => other.clone(),
            }
        }
        fn is_int_like(t: &Type) -> bool {
            match peel(t) {
                Type::Int | Type::Int32 | Type::Uint => true,
                Type::Custom(name) => {
                    matches!(name.as_str(), "int" | "i64" | "i32" | "isize" | "usize")
                }
                _ => false,
            }
        }
        fn is_float_like(t: &Type) -> bool {
            match peel(t) {
                Type::Float => true,
                Type::Custom(name) => matches!(name.as_str(), "float" | "f64" | "f32"),
                _ => false,
            }
        }
        wj.len() == rt.len()
            && wj.iter().zip(rt.iter()).all(|(a, b)| {
                peel(a) == peel(b)
                    || (is_int_like(a) && is_int_like(b))
                    || (is_float_like(a) && is_float_like(b))
            })
    }

    /// Fully-qualified Rust path for a scanned runtime type
    /// (`HttpMethod` → `windjammer_runtime::http::HttpMethod`).
    pub fn runtime_rust_path_for_type(&self, type_name: &str) -> Option<String> {
        let module = self.runtime_module_for_type(type_name)?;
        let stem = self.runtime_rust_stem(module).unwrap_or(module);
        let base = type_name.rsplit("::").next().unwrap_or(type_name);
        Some(format!("windjammer_runtime::{stem}::{base}"))
    }

    /// Public types exported by a scanned runtime module (`regex` → `["Regex"]`).
    pub fn runtime_exported_types_for_module(&self, wj_name: &str) -> Vec<&str> {
        let mut out: Vec<&str> = Vec::new();
        if let Some(types) = self.runtime_exported_types.get(wj_name) {
            out.extend(types.iter().map(String::as_str));
        }
        if let Some(g) = &self.global_fallback {
            for t in g.runtime_exported_types_for_module(wj_name) {
                if !out.contains(&t) {
                    out.push(t);
                }
            }
        }
        out
    }

    /// Record scanned struct fields for a runtime type.
    pub fn register_runtime_type_fields(&mut self, type_name: &str, fields: Vec<(String, String)>) {
        if type_name.is_empty() || fields.is_empty() {
            return;
        }
        self.runtime_type_fields
            .insert(type_name.to_string(), fields);
    }

    /// Scanned fields of a runtime struct (`ServerRequest` → query/headers/body).
    pub fn runtime_type_fields(&self, type_name: &str) -> &[(String, String)] {
        let base = type_name.rsplit("::").next().unwrap_or(type_name);
        if let Some(f) = self.runtime_type_fields.get(base) {
            return f.as_slice();
        }
        self.global_fallback
            .as_ref()
            .map(|g| g.runtime_type_fields(type_name))
            .unwrap_or(&[])
    }

    /// Record a runtime struct that does not derive `Copy` (scanned from `#[derive(...)]`).
    pub fn register_runtime_non_copy_type(&mut self, type_name: &str) {
        if type_name.is_empty() {
            return;
        }
        self.runtime_non_copy_types.insert(type_name.to_string());
    }

    /// True when a scanned runtime struct is not `Copy` in Rust (`Row`, `Connection`, …).
    pub fn runtime_type_is_non_copy(&self, type_name: &str) -> bool {
        let base = type_name.rsplit("::").next().unwrap_or(type_name);
        if self.runtime_non_copy_types.contains(base) {
            return true;
        }
        self.global_fallback
            .as_ref()
            .is_some_and(|g| g.runtime_type_is_non_copy(type_name))
    }

    /// All runtime struct names registered as non-`Copy`.
    pub fn runtime_non_copy_types(&self) -> impl Iterator<Item = &str> {
        self.runtime_non_copy_types.iter().map(String::as_str)
    }

    /// Record a runtime struct that does not derive `Clone` (scanned from `#[derive(...)]`).
    pub fn register_runtime_non_clone_type(&mut self, type_name: &str) {
        if type_name.is_empty() {
            return;
        }
        self.runtime_non_clone_types.insert(type_name.to_string());
    }

    /// True when a scanned runtime struct has no `Clone` impl (`Connection`).
    pub fn runtime_type_is_non_clone(&self, type_name: &str) -> bool {
        let base = type_name.rsplit("::").next().unwrap_or(type_name);
        if self.runtime_non_clone_types.contains(base) {
            return true;
        }
        self.global_fallback
            .as_ref()
            .is_some_and(|g| g.runtime_type_is_non_clone(type_name))
    }

    /// Mark a scanned callee as a taint sanitizer (`/// wj-taint: sanitizer`).
    pub fn register_taint_sanitizer(&mut self, qualified_name: &str) {
        if qualified_name.is_empty() {
            return;
        }
        self.taint_sanitizer_callees
            .insert(qualified_name.to_string());
        if !qualified_name.starts_with("std::") {
            self.taint_sanitizer_callees
                .insert(format!("std::{qualified_name}"));
        }
    }

    /// True when the callee was scanned as a taint sanitizer.
    pub fn is_taint_sanitizer(&self, qualified_name: &str) -> bool {
        if self.taint_sanitizer_callees.contains(qualified_name) {
            return true;
        }
        let simple = qualified_name.rsplit("::").next().unwrap_or(qualified_name);
        let suffix = format!("::{simple}");
        if self
            .taint_sanitizer_callees
            .iter()
            .any(|k| k == qualified_name || k.ends_with(&suffix))
        {
            return true;
        }
        self.global_fallback
            .as_ref()
            .is_some_and(|g| g.is_taint_sanitizer(qualified_name))
    }
}
