//! Function signature storage and lookup for ownership inference.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::OnceLock;

use crate::parser::Type;

use super::OwnershipMode;

mod derived;
mod identity;
mod runtime_std;
mod snapshot;
pub use snapshot::{install_layer_store, shared_entry, LayerStore};

/// True when `a` and `b` differ only by shared/mut ref wrapping of the same inner type
/// (codegen ownership demotion of one function, not a cross-module overload).
fn param_types_are_ownership_refinement(a: &Type, b: &Type) -> bool {
    if a == b {
        return true;
    }
    fn peel(t: &Type) -> Type {
        match t {
            Type::Reference(inner) | Type::MutableReference(inner) => (**inner).clone(),
            other => other.clone(),
        }
    }
    peel(a) == peel(b)
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FunctionSignature {
    pub name: String,
    pub param_types: Vec<Type>,
    /// AST/metadata param types — never mutated by body Phase 3 Reference wrap.
    pub formal_param_types: Vec<Type>,
    pub param_ownership: Vec<OwnershipMode>,
    pub return_type: Option<Type>,
    pub return_ownership: OwnershipMode,
    pub has_self_receiver: bool,
    pub is_extern: bool,
    /// Codegen refresh: `true` when generated Rust emits `&T` for this param index.
    pub emitted_rust_ref_params: Option<Vec<bool>>,
    /// Codegen refresh: `true` when the emitted formal is `&String` (`@string_ref`),
    /// distinct from `&str` (Phase-2 / readonly text).
    pub string_ref_string_formal_params: Option<Vec<bool>>,
    /// Callee params returned via field extraction only (`key.bytes`); not a full move for callers.
    pub field_extract_params: Option<Vec<bool>>,
    /// WJ-owned formal that only forwards the param to a borrowing callee (`has_key` → `get`).
    pub forwarding_borrow_params: Option<Vec<bool>>,
}

impl Default for FunctionSignature {
    fn default() -> Self {
        Self {
            name: String::new(),
            param_types: Vec::new(),
            formal_param_types: Vec::new(),
            param_ownership: Vec::new(),
            return_type: None,
            return_ownership: OwnershipMode::Owned,
            has_self_receiver: false,
            is_extern: false,
            emitted_rust_ref_params: None,
            string_ref_string_formal_params: None,
            field_extract_params: None,
            forwarding_borrow_params: None,
        }
    }
}

impl FunctionSignature {
    /// True when `param_types`/`param_ownership` include a leading `Self` slot for
    /// instance methods, even if `has_self_receiver` was lost in metadata export.
    pub fn has_self_receiver_slot(&self) -> bool {
        if self.has_self_receiver {
            return true;
        }
        self.param_types
            .first()
            .is_some_and(|t| matches!(t, Type::Custom(name) if name == "Self"))
    }

    fn self_receiver_slot_count(&self) -> usize {
        usize::from(self.has_self_receiver_slot())
    }

    /// Map a call-site argument index to the corresponding parameter index,
    /// accounting for implicit `self` receivers.
    ///
    /// When a self slot is present, `param_ownership[0]` and `param_types[0]`
    /// correspond to `self`, so the first user-supplied argument maps to index 1.
    pub fn arg_param_index(&self, arg_index: usize) -> usize {
        arg_index + self.self_receiver_slot_count()
    }

    /// Get the ownership mode for a call-site argument, accounting for `self`.
    pub fn param_ownership_for_arg(&self, arg_index: usize) -> Option<&OwnershipMode> {
        self.param_ownership.get(self.arg_param_index(arg_index))
    }

    /// Get the type for a call-site argument, accounting for `self`.
    pub fn param_type_for_arg(&self, arg_index: usize) -> Option<&Type> {
        self.param_types.get(self.arg_param_index(arg_index))
    }

    /// Formal parameter type at `idx` (AST/metadata). Falls back to `param_types` when
    /// `formal_param_types` is empty (legacy signatures).
    pub fn formal_param_type(&self, idx: usize) -> Option<&Type> {
        if !self.formal_param_types.is_empty() {
            self.formal_param_types.get(idx)
        } else {
            self.param_types.get(idx)
        }
    }

    /// Formal parameter type for a call-site argument index, accounting for `self`.
    pub fn formal_param_type_for_arg(&self, arg_index: usize) -> Option<&Type> {
        self.formal_param_type(self.arg_param_index(arg_index))
    }

    /// True when codegen recorded an `&String` (`@string_ref`) formal for this arg.
    pub fn string_ref_string_formal_for_arg(&self, arg_index: usize) -> bool {
        let idx = self.arg_param_index(arg_index);
        self.string_ref_string_formal_params
            .as_ref()
            .and_then(|flags| flags.get(idx).copied())
            == Some(true)
    }
}

static STDLIB_BASELINE: OnceLock<SignatureRegistry> = OnceLock::new();

use super::trait_key_set::TraitKeySet;

mod aliases;
mod collisions;
mod declarations;
mod insertion;
mod layers;
mod lookup;
mod merge;
mod module_aliases;
mod runtime_emit_names;
mod runtime_registry;
mod taint_sanitizers;
mod trait_keys;

#[derive(Debug, Clone)]
pub struct SignatureRegistry {
    /// Ordered so every iteration (and every "first match" fallback) is deterministic.
    pub signatures: std::collections::BTreeMap<String, FunctionSignature>,
    /// Param-type mismatches (namespace collisions) — used for int→float cast safety.
    type_collision_keys: HashSet<String>,
    /// Same param types but different ownership — used for auto-borrow safety.
    ownership_collision_keys: HashSet<String>,
    method_index: HashMap<String, Vec<String>>,
    /// Keys registered from trait definitions (e.g. `AccountReader::list_accounts`).
    /// Used by `apply_trait_owned_string_call_site_contracts` to avoid matching
    /// unrelated impl methods with the same name suffix.
    trait_method_keys: TraitKeySet,
    /// `Type::method` keys from `impl Trait for Type` (not inherent impls).
    /// Write-back restores trait AST `string` onto these without touching
    /// inherent homonyms (`DbReportReader::report_lines`).
    trait_impl_method_keys: HashSet<String>,
    /// Keys two impls of one type define with different formals (`Mul<f32>` and `Mul<V>`); not in the snapshot.
    overloads: identity::Overloads,
    impl_method_traits: BTreeMap<String, String>, // `Type::method` of `impl Trait for Type` -> the declared `Trait`
    /// Types and extension traits the dependencies declare.
    dependency: identity::DependencyFacts,
    /// `Type::method` keys of inherent impls (`impl Type`) the program declares.
    pub(super) inherent_method_keys: HashSet<String>,
    /// WJ `std::module` names populated by the runtime scanner (`http`, `csv` from
    /// `csv_mod.rs`, `async` from `async_runtime.rs`) — never a hand-maintained list.
    runtime_std_modules: BTreeSet<String>,
    /// WJ module name → rust file stem (`csv` → `csv_mod`, `http` → `http`).
    /// Only populated from scanned `windjammer-runtime/src/*.rs` files, not `std/*.wj`.
    runtime_std_rust_stems: BTreeMap<String, String>,
    /// Scanned `impl Type` in a runtime module file → WJ module (`Connection` → `db`).
    runtime_type_modules: HashMap<String, String>,
    /// Public types exported by a runtime module (`regex` → `Regex` from `pub use`).
    runtime_exported_types: HashMap<String, Vec<String>>,
    /// Scanned `pub struct` fields (`ServerRequest` → `[("query", "HashMap<…>"), …]`).
    runtime_type_fields: HashMap<String, Vec<(String, String)>>,
    /// Runtime `pub struct` names without `Copy` in `#[derive(...)]` (`Row`, `Connection`, …).
    /// Empty WJ std stubs must not be treated as Copy when indexing/moving at call sites.
    runtime_non_copy_types: HashSet<String>,
    /// Runtime `pub struct` names without `Clone` in `#[derive(...)]` (`Connection`).
    /// Auto-clone must not emit `.clone()` for these — rustc E0599; reuse must borrow.
    runtime_non_clone_types: HashSet<String>,
    /// Qualified callees marked `wj-taint: sanitizer` in scanned runtime source.
    taint_sanitizer_callees: HashSet<String>,
    /// Read-only fallback for cross-file lookups without cloning the full crate registry.
    global_fallback: Option<std::sync::Arc<SignatureRegistry>>,
    derived: derived::DerivedTables,
}

impl Default for SignatureRegistry {
    fn default() -> Self {
        Self::new()
    }
}

/// Parameter types compared without the receiver slot: `self` is registered as `&Self`,
/// `Self` or the concrete type depending on the pass, which is never a real collision.
fn param_types_differ_ignoring_receiver(a: &FunctionSignature, b: &FunctionSignature) -> bool {
    if a.has_self_receiver
        && b.has_self_receiver
        && !a.param_types.is_empty()
        && !b.param_types.is_empty()
    {
        return a.param_types[1..] != b.param_types[1..]
            || a.param_types.len() != b.param_types.len();
    }
    a.param_types != b.param_types
}

impl SignatureRegistry {
    /// Shared stdlib baseline (loaded once). Prefer this over `new()` when only
    /// reading stdlib / meta signatures — avoids cloning the full HashMap.
    pub fn stdlib() -> &'static SignatureRegistry {
        STDLIB_BASELINE.get_or_init(|| {
            // Runtime `&str` APIs live in the fallback layer: owned-`string` stubs shadow them in
            // `signatures` without erasing the borrow contract (`get_fallback_signature`, prefer_shared_ref).
            crate::debug_env::phase("registry-start");
            let runtime = snapshot::scanned_runtime_layer();
            crate::debug_env::phase("registry-runtime-layer");
            let mut registry = SignatureRegistry::layered(std::sync::Arc::new(runtime));
            Self::load_stdlib_meta(&mut registry);
            crate::debug_env::phase("registry-stdlib-meta");
            super::primitive_float_signatures::register_primitive_float_signatures(&mut registry);
            super::primitive_int_signatures::register_primitive_int_signatures(&mut registry);
            // Re-apply the runtime boundary last so `get_signature` is the Rust API
            // (`strings::contains` needle `&str`, not owned `string`).
            crate::stdlib_scanner::register_rust_std_boundary_signatures(&mut registry);
            registry.restore_runtime_borrowed_strings_signatures();
            crate::debug_env::phase("registry-boundary");
            registry
        })
    }

    pub fn new() -> Self {
        crate::debug_env::count(crate::debug_env::Stage::RegistryCopy);
        Self::stdlib().clone()
    }

    /// Lightweight empty registry (no stdlib) for building deltas.
    pub fn empty() -> Self {
        SignatureRegistry {
            signatures: std::collections::BTreeMap::new(),
            type_collision_keys: HashSet::new(),
            ownership_collision_keys: HashSet::new(),
            method_index: HashMap::new(),
            trait_method_keys: TraitKeySet::default(),
            trait_impl_method_keys: HashSet::new(),
            impl_method_traits: BTreeMap::new(),
            overloads: Default::default(),
            dependency: Default::default(),
            inherent_method_keys: HashSet::new(),
            runtime_std_modules: BTreeSet::new(),
            runtime_std_rust_stems: BTreeMap::new(),
            runtime_type_modules: HashMap::new(),
            runtime_exported_types: HashMap::new(),
            runtime_type_fields: HashMap::new(),
            runtime_non_copy_types: HashSet::new(),
            runtime_non_clone_types: HashSet::new(),
            taint_sanitizer_callees: HashSet::new(),
            global_fallback: None,
            derived: Default::default(),
        }
    }

    /// Local registry with read-through to a shared global registry (O(1) setup vs full clone).
    pub fn layered(global: std::sync::Arc<SignatureRegistry>) -> Self {
        let mut registry = Self::empty();
        registry.global_fallback = Some(global);
        registry
    }
}

/// Ownership-only changes from one analysis pass (avoids full registry clone).
#[derive(Debug, Clone, Default)]
pub struct SignatureDelta {
    pub changed: HashMap<String, FunctionSignature>,
}

#[cfg(test)]
mod tests;
