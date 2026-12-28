//! Registration of module and crate-prefix aliases for signature keys.

use super::*;

impl SignatureRegistry {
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
