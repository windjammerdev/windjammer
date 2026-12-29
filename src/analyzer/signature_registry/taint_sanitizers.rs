//! Registration and lookup of taint sanitizer functions.

use super::*;

impl SignatureRegistry {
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
