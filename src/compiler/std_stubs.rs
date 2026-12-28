//! `std/<module>.wj` stub sources that take part in a library build, and the runtime contracts their
//! (empty-bodied) analysis must not override.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use crate::analyzer::{FunctionSignature, OwnershipMode, SignatureRegistry};
use crate::parser::{Item, Type};

/// Stdlib stub files prepended to the sources of a build, plus the declared signatures captured before
/// convergence starts.
#[derive(Default)]
pub(crate) struct StdStubs {
    files: HashSet<PathBuf>,
    contracts: BTreeMap<String, FunctionSignature>,
}

impl StdStubs {
    /// Step 0 of a library build: find the stdlib modules the user files import and prepend their stub sources.
    /// Returns the imported module names alongside the stub set.
    pub(crate) fn prepend_sources(
        wj_files: &[PathBuf],
        stdlib_dir: Option<PathBuf>,
        sources: &mut Vec<(PathBuf, String)>,
    ) -> (HashSet<String>, Self) {
        let mut needed = HashSet::new();
        for file in wj_files {
            if let Ok(source) = std::fs::read_to_string(file) {
                needed.extend(crate::compiler::library_copy_registry::stdlib_modules_from_source(&source));
            }
        }
        let mut stubs = Self::default();
        if let Some(dir) = stdlib_dir.filter(|_| !needed.is_empty()) {
            for module in &needed {
                let file = dir.join(format!("{module}.wj"));
                if let Ok(source) = std::fs::read_to_string(&file) {
                    stubs.files.insert(file.clone());
                    sources.push((file, source));
                }
            }
        }
        (needed, stubs)
    }

    /// Step 0, once the sources are parsed: leave out of each stub the structs whose type the core surface
    /// (`std/rust_core.wji`) already declares, with their impls. `std/collections.wj` wraps `HashMap` in a
    /// `struct HashMap`: in the program's struct table it would make `HashMap::new()` a call on a program struct,
    /// whose key and value the numeric solver cannot see. A stub left with nothing but imports is dropped.
    pub(crate) fn drop_core_declared_structs(
        &mut self,
        sources: &mut Vec<(PathBuf, String)>,
        parsers: &mut Vec<crate::parser::Parser>,
        programs: &mut Vec<crate::parser::Program<'static>>,
    ) {
        if self.files.is_empty() {
            return;
        }
        let surface = crate::ir::stdlib_tables::shared_core_surface();
        let mut i = 0;
        while i < sources.len() {
            if self.files.contains(&sources[i].0) {
                // Decided by declaration, not by name: a stub struct is a wrapper of a core type only when the stub
                // itself imports that core type under an alias (`use std::collections::HashMap as RustHashMap`).
                // A stub struct that merely shares a name with a core type (`std/time.wj`'s own `Duration`) stays.
                let wrapped: HashSet<String> = programs[i]
                    .items
                    .iter()
                    .filter_map(|item| match item {
                        Item::Use {
                            path,
                            alias: Some(_),
                            ..
                        } => path.last().cloned(),
                        _ => None,
                    })
                    .filter(|leaf| surface.declares_type(leaf))
                    .collect();
                let declared =
                    |name: &str| wrapped.contains(name.split('<').next().unwrap_or(name).trim());
                programs[i].items.retain(|item| match item {
                    Item::Struct { decl, .. } => !declared(&decl.name),
                    Item::Impl { block, .. } => !declared(&block.type_name),
                    _ => true,
                });
                if programs[i].items.iter().all(|item| matches!(item, Item::Use { .. })) {
                    self.files.remove(&sources[i].0);
                    sources.remove(i);
                    parsers.remove(i);
                    programs.remove(i);
                    continue;
                }
            }
            i += 1;
        }
    }

    /// Snapshot the declared signatures (the runtime-facing contract) before the convergence rounds rewrite them.
    pub(crate) fn capture_contracts(&mut self, registry: &SignatureRegistry) {
        if !self.files.is_empty() {
            self.contracts = registry.signatures.clone();
        }
    }

    /// Stubs feed signature convergence, so a rebuild re-analyses them exactly like a clean build does.
    pub(crate) fn mark_reanalysis(&self, sources: &[(PathBuf, String)], reanalysis: &mut HashSet<usize>) {
        for (i, (file, _)) in sources.iter().enumerate() {
            if self.files.contains(file) {
                reanalysis.insert(i);
            }
        }
    }

    /// The signature to merge for `name` analyzed in `file`. A stub body never uses its parameters, so analysis
    /// infers `Borrowed` for a free function's `address: string` that the runtime takes by value
    /// (`http::server_serve`): the declared owned formal is kept. Methods keep the analyzed receiver mode
    /// (builder methods consume `self`).
    pub(crate) fn effective_sig<'a>(
        &self,
        file: &Path,
        file_stem: &str,
        name: &str,
        sig: &'a FunctionSignature,
    ) -> Cow<'a, FunctionSignature> {
        if !self.files.contains(file) || name.contains("::") || sig.has_self_receiver {
            return Cow::Borrowed(sig);
        }
        let Some(declared) = self.contracts.get(&format!("{file_stem}::{name}")) else {
            return Cow::Borrowed(sig);
        };
        if declared.param_ownership.len() != sig.param_ownership.len() {
            return Cow::Borrowed(sig);
        }
        let mut out = sig.clone();
        for (i, mode) in declared.param_ownership.iter().enumerate() {
            let formal_owned = declared
                .param_types
                .get(i)
                .is_some_and(|t| !matches!(t, Type::Reference(_) | Type::MutableReference(_)));
            if *mode == OwnershipMode::Owned && formal_owned && out.param_ownership[i] == OwnershipMode::Borrowed {
                out.param_ownership[i] = OwnershipMode::Owned;
                if let (Some(t), Some(d)) = (out.param_types.get_mut(i), declared.param_types.get(i)) {
                    *t = d.clone();
                }
            }
        }
        Cow::Owned(out)
    }
}

/// A standard-library function's formals are the runtime's (`server_serve(address: String, ..)`): a caller passing a
/// bare local says nothing about how the runtime function takes it, and the `std/<mod>.wj` stub's empty body would
/// otherwise be demoted to a borrow by bare-pass demotion. A bare name (glob import) counts when the programs define
/// no function of that name besides the stub.
pub(crate) fn runtime_owns_formals(callee_key: &str, sig: &FunctionSignature, programs: &[&crate::parser::Program]) -> bool {
    let runtime = crate::codegen::rust::runtime_signatures::runtime_signature(callee_key).or_else(|| {
        let bare = !callee_key.contains("::");
        let defs = programs
            .iter()
            .flat_map(|p| p.items.iter())
            .filter(|i| matches!(i, crate::parser::Item::Function { decl, .. } if decl.name == callee_key))
            .count();
        (bare && defs <= 1).then(|| SignatureRegistry::stdlib().find_unique_signature_ending_with(callee_key)).flatten()
    });
    runtime.is_some_and(|r| sig.param_types.len() == r.param_types.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(program: &crate::parser::Program) -> Vec<String> {
        program
            .items
            .iter()
            .filter_map(|i| match i {
                Item::Struct { decl, .. } => Some(format!("struct {}", decl.name)),
                Item::Impl { block, .. } => Some(format!("impl {}", block.type_name)),
                Item::Function { decl, .. } => Some(format!("fn {}", decl.name)),
                _ => None,
            })
            .collect()
    }

    /// The stub structs are left out by what the core surface declares, not by the stub's module name: a stub that
    /// is not `collections` but wraps `HashMap` loses its wrapper and keeps the rest (a `Duration` it declares itself, with no aliased import of the core type,
    /// stays), and a stub left with nothing but
    /// imports is dropped from the build.
    #[test]
    fn stub_structs_the_core_surface_declares_are_left_out_whatever_the_module() {
        let tmp = tempfile::tempdir().unwrap();
        let std_dir = tmp.path().join("std");
        std::fs::create_dir_all(&std_dir).unwrap();
        std::fs::write(
            std_dir.join("tallies.wj"),
            "use std::collections::HashMap as RustHashMap\n\npub struct HashMap<K, V> {\n    inner: RustHashMap<K, V>,\n}\n\nimpl<K, V> HashMap<K, V> {\n    pub fn new() -> HashMap<K, V> {\n        HashMap { inner: RustHashMap::new() }\n    }\n}\n\npub struct Duration {\n    pub ticks: i64,\n}\n\npub struct Tally {\n    pub n: i64,\n}\n\npub fn tally_of(n: i64) -> Tally {\n    Tally { n: n }\n}\n",
        )
        .unwrap();
        std::fs::write(std_dir.join("onlymaps.wj"), "use std::collections::HashSet as RustHashSet\n\npub struct HashSet<T> {\n    inner: RustHashSet<T>,\n}\n").unwrap();
        let user = tmp.path().join("main.wj");
        std::fs::write(&user, "use std::tallies::Tally\nuse std::onlymaps::HashSet\n\npub fn f() -> i64 {\n    0\n}\n").unwrap();

        let mut sources = vec![(user.clone(), std::fs::read_to_string(&user).unwrap())];
        let (_, mut stubs) = StdStubs::prepend_sources(&[user.clone()], Some(std_dir.clone()), &mut sources);
        assert_eq!(sources.len(), 3, "both stubs are prepended");
        let (mut parsers, mut programs): (Vec<_>, Vec<_>) =
            sources.iter().map(|(f, s)| crate::compiler::parse_wj_source(f, s).unwrap()).unzip();
        stubs.drop_core_declared_structs(&mut sources, &mut parsers, &mut programs);

        let files: Vec<&Path> = sources.iter().map(|(f, _)| f.as_path()).collect();
        assert_eq!(files.len(), 2, "the stub left with only imports is dropped: {files:?}");
        assert!(!files.contains(&std_dir.join("onlymaps.wj").as_path()), "{files:?}");
        assert_eq!((parsers.len(), programs.len()), (2, 2));
        let tallies = files.iter().position(|f| *f == std_dir.join("tallies.wj")).expect("the stub with a struct of its own stays");
        assert_eq!(names(&programs[tallies]), vec!["struct Duration", "struct Tally", "fn tally_of"]);
    }
}
