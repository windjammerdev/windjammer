//! Multipass library builds: sibling modules that pass bare bindings (`f(path)` not
//! `f(path.clone())`) signal that callee formals should demote to shared/mut borrow
//! (cross-crate Vec).

use crate::analyzer::{OwnershipMode, SignatureRegistry};
use crate::parser::{FunctionDecl, Item, Program, Statement, Type};
use callee_binding_probe::{collect_bare_callees_for_binding, non_self_param};
use hint_collection::{
    apply_bare_pass_hint, bare_pass_hint_should_skip, collect_bare_pass_hints, is_copy_formal_name,
};
use owned_formal_restore::{
    registry_key_is_type_qualified_method,
    restore_owned_formals_forwarded_to_owned_callees_with_cache,
    restore_pub_owned_non_copy_api_formals_with_cache,
};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

mod callee_binding_probe;
mod field_moves;
mod hard_owned_forwarding;
mod hint_collection;
mod owned_callee_forwarding;
mod owned_formal_restore;
mod param_usage;
mod readonly_borrow_passthrough;

pub use callee_binding_probe::param_whole_binding_returned;
pub use hard_owned_forwarding::param_forwards_fields_in_call_args_only;
pub use owned_callee_forwarding::param_used_only_as_match_scrutinee;
pub use owned_formal_restore::{
    restore_owned_formals_forwarded_to_owned_callees, restore_pub_owned_non_copy_api_formals,
};

/// One promote/restore pass's context: where each program sits in the crate (`module_paths[i]` is the module path
/// of `programs[i]`; empty when the caller does not know them) and the memo of `callee_arg_is_hard_owned` (a large
/// multi-crate project has ~16k sigs; uncached body walks are pathological). Owned by the pass entry point.
pub(crate) struct BarePassContext {
    enabled: bool,
    memo: RefCell<HashMap<(String, usize), bool>>,
    module_paths: Vec<Vec<String>>,
}

/// Which declaration a registry key names among the modules that declare a free function of its leaf name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DeclaringModule {
    /// The module paths are unknown: the caller keeps its program-order rule.
    Unknown,
    /// No module declares it.
    None,
    /// `programs[i]` declares it.
    One(usize),
    /// Several modules declare it and the key does not say which (a bare key no root declaration holds).
    Ambiguous,
}

impl BarePassContext {
    /// Memoizing context scoped to one pass over programs at `module_paths`.
    pub(crate) fn memoizing_in_modules(module_paths: &[Vec<String>]) -> Self {
        Self {
            enabled: true,
            memo: RefCell::new(HashMap::new()),
            module_paths: module_paths.to_vec(),
        }
    }

    /// Pass-through: every lookup recomputes (entry points outside a promote pass), module paths unknown.
    pub(crate) fn uncached() -> Self {
        Self::uncached_in_modules(&[])
    }

    /// Pass-through over programs at `module_paths`.
    pub(crate) fn uncached_in_modules(module_paths: &[Vec<String>]) -> Self {
        Self {
            enabled: false,
            memo: RefCell::new(HashMap::new()),
            module_paths: module_paths.to_vec(),
        }
    }

    fn get(&self, key: &(String, usize)) -> Option<bool> {
        self.memo.borrow().get(key).copied()
    }

    fn insert(&self, key: (String, usize), value: bool) {
        if self.enabled {
            self.memo.borrow_mut().insert(key, value);
        }
    }

    /// See [`declaring_module`], over this pass's module paths.
    pub(super) fn declaring_module(
        &self,
        registry_key: &str,
        candidates: impl IntoIterator<Item = usize>,
    ) -> DeclaringModule {
        declaring_module(&self.module_paths, registry_key, candidates)
    }
}

/// The program among `candidates` (indexes of the programs that declare a free function named like the key's leaf,
/// in program order) whose declaration the free-function key `registry_key` names (C3 lexical scope): `m::f` is the
/// one module `m` declares, and the bare `f` the crate root's. Otherwise the only candidate, when there is one; never
/// the first or last by module order. `module_paths[i]` is the module path of program `i` (empty: unknown).
fn declaring_module(
    module_paths: &[Vec<String>],
    registry_key: &str,
    candidates: impl IntoIterator<Item = usize>,
) -> DeclaringModule {
    if module_paths.is_empty() {
        return DeclaringModule::Unknown;
    }
    let key = registry_key.strip_prefix("crate::").unwrap_or(registry_key);
    let module = key.rsplit_once("::").map_or("", |(m, _)| m);
    let candidates: Vec<usize> = candidates.into_iter().collect();
    let path_of = |i: usize| {
        module_paths
            .get(i)
            .map(|p| p.join("::"))
            .unwrap_or_default()
    };
    if let Some(&exact) = candidates.iter().find(|&&i| path_of(i) == module) {
        return DeclaringModule::One(exact);
    }
    match candidates.as_slice() {
        [] => DeclaringModule::None,
        [only] => DeclaringModule::One(*only),
        _ => DeclaringModule::Ambiguous,
    }
}

/// Whether `registry_key` is a free-function key that names no one declaration: several modules declare its leaf
/// name and the key does not say which. Such a key's hints are vetoed: its signature is whichever homonym merged last.
pub(super) fn free_fn_key_is_ambiguous(
    programs: &[&Program],
    registry_key: &str,
    ctx: &BarePassContext,
) -> bool {
    !registry_key_is_type_qualified_method(registry_key)
        && declaring_program(programs, registry_key, ctx) == DeclaringModule::Ambiguous
}

/// Whether the free function `registry_key` names satisfies `pred`: the one declaration it resolves to by module
/// path, or, with the module paths unknown, any declaration of its leaf name.
pub(super) fn free_fn_named_satisfies(
    programs: &[&Program],
    registry_key: &str,
    ctx: &BarePassContext,
    pred: impl Fn(&FunctionDecl) -> bool,
) -> bool {
    match declaring_program(programs, registry_key, ctx) {
        DeclaringModule::Unknown => programs.iter().any(|program| {
            program.items.iter().any(|item| {
                matches!(item, Item::Function { decl, .. }
                    if owned_formal_restore::registry_key_simple_name_is(registry_key, &decl.name)
                        && pred(decl))
            })
        }),
        DeclaringModule::One(i) => {
            free_fn_named_by_key(programs[i], registry_key).is_some_and(pred)
        }
        DeclaringModule::None | DeclaringModule::Ambiguous => false,
    }
}

fn declaring_program(
    programs: &[&Program],
    registry_key: &str,
    ctx: &BarePassContext,
) -> DeclaringModule {
    let candidates = programs
        .iter()
        .enumerate()
        .filter(|(_, p)| free_fn_named_by_key(p, registry_key).is_some())
        .map(|(i, _)| i);
    ctx.declaring_module(registry_key, candidates)
}

/// `program`'s top-level function named like `registry_key`'s leaf.
fn free_fn_named_by_key<'p>(
    program: &'p Program,
    registry_key: &str,
) -> Option<&'p FunctionDecl<'p>> {
    program.items.iter().find_map(|item| match item {
        Item::Function { decl, .. }
            if owned_formal_restore::registry_key_simple_name_is(registry_key, &decl.name) =>
        {
            Some(decl)
        }
        _ => None,
    })
}

/// Precomputed AST indexes for bare-pass restore (P3.585).
///
/// Without this, `restore_pub_owned_non_copy_api_formals` rescans every program
/// body for each of ~O(registry × params) slots — minutes/CPU-bound on
/// a database project `a large multi-crate project` (~1k files, ~16k sigs).
struct ProgramLookup<'a> {
    /// Free-function simple name → its declarations, as `(program index, decl)` in program order (body + pub
    /// checks resolve a key among them by module path, see [`declaring_module`]).
    free_fns: HashMap<String, Vec<(usize, &'a FunctionDecl<'a>)>>,
    /// `module_paths[i]` is the module path of program `i` (empty: unknown).
    module_paths: Vec<Vec<String>>,
    /// `(TypeLeaf, method)` → method decl.
    methods: HashMap<(String, String), &'a FunctionDecl<'a>>,
    /// Callee simple names that appear in a multi-callee bare-pass probe
    /// (`buf_len(buf)` + `decode_startup(buf)`).
    multi_bare_targets: HashSet<String>,
}

impl<'a> ProgramLookup<'a> {
    fn build(programs: &'a [&Program<'a>], ctx: &BarePassContext) -> Self {
        let mut free_fns: HashMap<String, Vec<(usize, &'a FunctionDecl<'a>)>> = HashMap::new();
        let mut methods = HashMap::new();
        let mut multi_bare_targets = HashSet::new();
        for (i, program) in programs.iter().enumerate() {
            for item in &program.items {
                match item {
                    Item::Function { decl, .. } if decl.parent_type.is_none() => {
                        Self::note_multi_bare(decl, &mut multi_bare_targets);
                        free_fns
                            .entry(decl.name.clone())
                            .or_default()
                            .push((i, decl));
                    }
                    Item::Impl { block, .. } => {
                        for method in &block.functions {
                            Self::note_multi_bare(method, &mut multi_bare_targets);
                            methods.insert((block.type_name.clone(), method.name.clone()), method);
                        }
                    }
                    _ => {}
                }
            }
        }
        Self {
            free_fns,
            module_paths: ctx.module_paths.clone(),
            methods,
            multi_bare_targets,
        }
    }

    fn note_multi_bare(decl: &FunctionDecl<'_>, multi_bare_targets: &mut HashSet<String>) {
        for param in decl.parameters.iter().filter(|p| p.name != "self") {
            let mut callees = std::collections::BTreeSet::new();
            collect_bare_callees_for_binding(decl.body.as_slice(), &param.name, &mut callees);
            if callees.len() >= 2 {
                multi_bare_targets.extend(callees);
            }
        }
    }

    /// The free function `callee_key` names (see [`declaring_module`]); with the module paths unknown, the last
    /// declaration of its leaf name.
    fn free_fn(&self, callee_key: &str) -> Option<&'a FunctionDecl<'a>> {
        let simple = callee_key.rsplit("::").next().unwrap_or(callee_key);
        let decls = self.free_fns.get(simple)?;
        match declaring_module(
            &self.module_paths,
            callee_key,
            decls.iter().map(|(i, _)| *i),
        ) {
            DeclaringModule::Unknown => decls.last().map(|(_, d)| *d),
            DeclaringModule::One(i) => decls.iter().find(|(j, _)| *j == i).map(|(_, d)| *d),
            DeclaringModule::None | DeclaringModule::Ambiguous => None,
        }
    }

    fn is_pub_free_fn(&self, callee_key: &str) -> bool {
        self.free_fn(callee_key)
            .is_some_and(|decl| decl.is_pub && decl.parent_type.is_none())
    }

    fn pub_free_fn(&self, callee_key: &str) -> Option<&'a FunctionDecl<'a>> {
        if registry_key_is_type_qualified_method(callee_key) {
            return None;
        }
        self.free_fn(callee_key)
            .filter(|decl| decl.is_pub && decl.parent_type.is_none())
    }

    /// O(1) — must not rescan programs per registry×param slot (P3.622 follow-up).
    fn declares_pub_owned_custom_formal_at(
        &self,
        callee_key: &str,
        param_idx: usize,
        copy_types: &std::collections::HashSet<String>,
    ) -> bool {
        let Some(decl) = self.pub_free_fn(callee_key) else {
            return false;
        };
        non_self_param(&decl.parameters, param_idx).is_some_and(|p| {
            matches!(&p.type_, Type::Custom(name)
                if !crate::codegen::rust::types::is_windjammer_text_type(&p.type_)
                    && !is_copy_formal_name(name, copy_types))
        })
    }

    fn function_body(
        &self,
        registry_key: &str,
        param_idx: usize,
    ) -> Option<(&'a str, &'a [&'a Statement<'a>])> {
        let simple = registry_key.rsplit("::").next().unwrap_or(registry_key);
        let decl = if registry_key_is_type_qualified_method(registry_key) {
            let parent_leaf = registry_key
                .rsplit_once("::")
                .map(|(p, _)| p.rsplit("::").next().unwrap_or(p))
                .unwrap_or(registry_key);
            self.methods
                .get(&(parent_leaf.to_string(), simple.to_string()))
                .copied()
        } else {
            self.free_fn(registry_key)
        }?;
        let param = non_self_param(&decl.parameters, param_idx)?;
        Some((param.name.as_str(), decl.body.as_slice()))
    }
}

/// Scan all library programs for bare-identifier call sites and promote callee
/// `param_ownership` in the merged global registry before per-file codegen.
/// The module paths are unknown here (unit tests only); builds call
/// [`promote_callees_from_bare_pass_callers_in_modules`].
#[cfg(test)]
pub fn promote_callees_from_bare_pass_callers(
    registry: &mut SignatureRegistry,
    programs: &[&Program],
    copy_types: &std::collections::HashSet<String>,
) {
    promote_callees_from_bare_pass_callers_in_modules(registry, programs, &[], copy_types);
}

/// Scan all library programs for bare-identifier call sites and promote callee `param_ownership` in the merged
/// global registry before per-file codegen, knowing each program's module path (`module_paths[i]` is the path of
/// `programs[i]`; a missing entry is the crate root). A plain call records its hints on the function its own module
/// declares or imports, never on a same-named function of a sibling module, and a key's body is its own module's.
pub fn promote_callees_from_bare_pass_callers_in_modules(
    registry: &mut SignatureRegistry,
    programs: &[&Program],
    module_paths: &[Vec<String>],
    copy_types: &std::collections::HashSet<String>,
) {
    let cache = BarePassContext::memoizing_in_modules(module_paths);
    let mut hints: Vec<(String, usize, OwnershipMode)> = Vec::new();
    for (i, program) in programs.iter().enumerate() {
        let module_path = module_paths.get(i).map(Vec::as_slice).unwrap_or(&[]);
        collect_bare_pass_hints(
            program,
            module_path,
            programs,
            registry,
            copy_types,
            &mut hints,
        );
    }
    hints.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
    hints.dedup_by(|a, b| a.0 == b.0 && a.1 == b.1);
    for (callee_key, param_idx, mode) in hints {
        if bare_pass_hint_should_skip(
            programs,
            registry,
            &callee_key,
            param_idx,
            mode,
            copy_types,
            &cache,
        ) {
            continue;
        }
        apply_bare_pass_hint(registry, &callee_key, param_idx, mode);
    }
    restore_pub_owned_non_copy_api_formals_with_cache(registry, programs, &cache);
    // wrappers that forward bare into owned FFI/`Vec` formals must
    // stay owned — demoting to `&Vec` then bare-passing into `*_ffi(Vec)` is E0308.
    restore_owned_formals_forwarded_to_owned_callees_with_cache(registry, programs, &cache);
}

#[cfg(test)]
mod tests;
