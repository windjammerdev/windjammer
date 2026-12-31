//! Crate-wide inputs the library multipass hands each file's code generator.

use crate::analyzer::SignatureRegistry;
use crate::codegen::rust::CodeGenerator;
use crate::CompilationTarget;
use std::collections::{HashMap, HashSet};
use std::path::Path;

/// Stdlib field/enum shapes + FQ Rust paths (`HttpMethod` -> `windjammer_runtime::http::HttpMethod`) so string -> unit-enum
/// coercion works even when the cargo-test binary's exe-relative std lookup fails mid-session, and so sibling imports
/// alone resolve without E0433.
pub(super) fn apply_stdlib_api_types(
    codegen: &mut CodeGenerator<'_>,
    needed_stdlib_modules: &HashSet<String>,
    config: &crate::compiler_config::CompilerConfig,
) {
    if needed_stdlib_modules.is_empty() {
        return;
    }
    let (std_fields, std_variants, std_paths) = super::library_copy_registry::collect_stdlib_api_types_for_modules(
        needed_stdlib_modules,
        config.stdlib_path.as_deref(),
    );
    if !std_fields.is_empty() {
        codegen.set_global_struct_field_types(std_fields);
    }
    if !std_variants.is_empty() {
        codegen.set_global_enum_variant_types(std_variants);
    }
    if !std_paths.is_empty() {
        codegen.set_stdlib_type_rust_paths(std_paths);
    }
}

/// `PartialEq` (and Debug/Clone derivability) of a struct whose fields are declared in another module of this crate: decided once over every module's
/// declarations (a per-file pass cannot see them). `registries` is (Copy, explicit Copy, non-Copy) types.
pub(super) fn crate_partial_eq_types(
    programs: &[crate::parser::Program<'_>],
    registries: (&HashSet<String>, &HashSet<String>, &HashSet<String>),
    target: CompilationTarget,
    trait_names: &std::sync::Arc<crate::resolve::PackageTraitNames>,
) -> crate::codegen::rust::trait_derivation::CrateDeclFacts {
    let mut g = CodeGenerator::new_for_module(SignatureRegistry::new(), target);
    g.set_package_trait_names(trait_names.clone());
    g.set_copy_types_registry(registries.0.clone());
    g.set_explicit_copy_types_registry(registries.1.clone());
    g.set_non_copy_types_registry(registries.2.clone());
    let all: Vec<&crate::parser::Program<'_>> = programs.iter().collect();
    // which structs cannot derive Debug/Clone is decided over the same declarations, first (the PartialEq facts read it): a struct
    // and the struct that holds it agree whichever file is generated first
    g.collect_trait_object_types_all(&all);
    g.collect_partial_eq_types_all(&all);
    (g.partial_eq_types_snapshot(), g.crate_derive_facts_snapshot())
}

/// Where each file's code is written and where its bare imports start: the output root, the source root, and the starts
/// name resolution decides for the program under the source root (`crate::check::import_starts`, once per build).
pub(super) struct Placing<'p> {
    output_root: &'p Path,
    source_root: &'p Path,
    import_starts: crate::check::ImportStarts,
}

impl<'p> Placing<'p> {
    pub(super) fn new(output_root: &'p Path, source_root: &'p Path) -> Self {
        let import_starts = crate::check::import_starts(source_root);
        Self {
            output_root,
            source_root,
            import_starts,
        }
    }

    /// The generator of `file` learns where its Rust file is written, its source file and where its bare imports start.
    pub(super) fn place(&self, codegen: &mut CodeGenerator<'_>, file: &Path, output_file: &Path) {
        codegen.set_output_position(output_file, self.output_root, self.source_root);
        codegen.set_source_file(file);
        codegen.set_import_starts(self.import_starts.of_file(file));
    }
}

/// Which built-in trait each trait name means, in every file of the library.
pub(super) fn package_trait_names(
    source_root: &std::path::Path,
    sources: &[(std::path::PathBuf, String)],
    programs: &[crate::parser::Program<'static>],
) -> std::sync::Arc<crate::resolve::PackageTraitNames> {
    let files: Vec<_> = sources
        .iter()
        .zip(programs)
        .map(|((file, _), program)| {
            crate::resolve::ParsedFile::new(
                crate::resolve::module_path_from_file(source_root, file),
                file.clone(),
                program,
            )
        })
        .collect();
    std::sync::Arc::new(crate::resolve::PackageTraitNames::new(&files))
}

/// The methods of every trait of the library as its implementations need them, whichever file those are in. The traits are
/// registered from all files first, then each file's implementations are read by themselves: one program of every item
/// would hold the whole library twice.
pub(super) fn analyzed_trait_methods(
    copy_structs: HashSet<String>,
    (trait_names, trait_receivers): (
        &std::sync::Arc<crate::resolve::PackageTraitNames>,
        &std::sync::Arc<crate::analyzer::trait_receivers::TraitReceivers>,
    ),
    programs: &[crate::parser::Program<'static>],
    registry: &SignatureRegistry,
) -> HashMap<String, HashMap<String, crate::analyzer::AnalyzedFunction<'static>>> {
    let mut analyzer = crate::analyzer::Analyzer::new_with_copy_structs(copy_structs)
        .with_trait_names(trait_names);
    analyzer.trait_receivers = trait_receivers.clone();
    for program in programs {
        analyzer
            .register_traits_from_program(program)
            .unwrap_or_else(|e| crate::neprintln!("Trait registration warning: {}", e));
    }
    for program in programs {
        if let Err(e) = analyzer.infer_trait_signatures_from_impls(program, registry) {
            crate::neprintln!("Cross-file trait inference warning: {}", e);
        }
    }
    analyzer.analyzed_trait_methods
}

/// Numeric inference that knows the string constants and the constants' types of the dependencies (crate name -> the
/// directory of its `metadata.json`).
pub(super) fn numeric_inference_with_dependencies(
    external_paths: &std::collections::HashMap<String, std::path::PathBuf>,
) -> crate::ir::numeric_bridge::UnifiedNumericInference {
    let mut inference = crate::ir::numeric_bridge::UnifiedNumericInference::new();
    if !external_paths.is_empty() {
        inference.set_external_crate_metadata_paths(external_paths);
        for (key, dir) in external_paths {
            for name in crate::metadata::load_string_const_names(dir) {
                inference.register_string_const(&name);
            }
            inference.add_external_crate_consts(
                key,
                crate::metadata::load_const_types_from_metadata(dir),
            );
        }
    }
    inference
}
