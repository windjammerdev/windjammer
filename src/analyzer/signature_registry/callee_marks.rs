//! What the runtime scan marks a function with, besides its signature: it never returns, its result is safe text.

use super::SignatureRegistry;

impl SignatureRegistry {
    /// Record a scanned runtime function declared `-> !`.
    pub(crate) fn register_never_returning(&mut self, qualified_name: &str) {
        self.never_returning.insert(qualified_name.to_string());
    }

    /// The runtime function `module::name` is declared `-> !`.
    pub fn never_returns(&self, qualified_name: &str) -> bool {
        self.layers()
            .any(|r| r.never_returning.contains(qualified_name))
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
        let simple = qualified_name.rsplit("::").next().unwrap_or(qualified_name);
        let suffix = format!("::{simple}");
        self.layers().any(|r| {
            let marked = &r.taint_sanitizer_callees;
            marked.contains(qualified_name) || marked.iter().any(|k| k.ends_with(&suffix))
        })
    }
}
