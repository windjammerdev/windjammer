//! A library build's per-file IR lowering: each file is lowered with the library's struct fields, the file's own
//! declarations winning over a homonym elsewhere, and dependency crates' structs bound by the file's imports
//! (`crate_struct_scope`).

use super::crate_struct_scope::{self, CrateStructs, FieldTypes};
use crate::analyzer::{AnalyzedFunction, SignatureRegistry};
use crate::ir::pipeline::DiagnosticSeverity;
use crate::ir::{IrModule, IrPipeline};
use crate::parser::ast::types::Type;
use crate::parser::Program;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub(crate) struct LibraryIrLowering {
    pipeline: IrPipeline,
    library: FieldTypes,
    crates: CrateStructs,
    /// This round's IR errors, printed once the rounds settle.
    errors: Vec<String>,
}

impl LibraryIrLowering {
    /// Field and variant-payload types of every file of the library (an enum declared in another module types
    /// `Shape::Sphere(0.5)`), over the merged struct fields; the first declaration of a name is kept. Each dependency
    /// crate's structs are read from `external_paths`.
    ///
    /// A `std/<module>.wj` stub's placeholder struct under a core surface name (`struct HashMap<K, V> { inner: .. }`)
    /// is not a program declaration: the name is std's surface type, as in a single-file build
    /// (`FileCompiler::register_struct_field_types`). Left in the table, it read as a program homonym, so
    /// `HashMap::new()` lost its core-surface typing and the map's values were opaque to width inference. The stub
    /// file itself still sees its own declarations (`with_file_field_types`). `is_std_stub(i)` says whether
    /// `programs[i]` is such a stub.
    pub(crate) fn new(
        global: &FieldTypes,
        programs: &[Program<'static>],
        external_paths: &HashMap<String, PathBuf>,
        is_std_stub: impl Fn(usize) -> bool,
    ) -> Self {
        let mut library = global.clone();
        let mut program_declared: HashSet<String> = HashSet::new();
        let mut std_placeholders: Vec<(String, HashMap<String, Type>)> = Vec::new();
        for (i, p) in programs.iter().enumerate() {
            let std_stub = is_std_stub(i);
            for (k, v) in crate::type_inference::struct_field_registry::local_struct_field_table(p)
            {
                if std_stub && is_core_surface_name(&k) {
                    std_placeholders.push((k, v));
                    continue;
                }
                if !std_stub {
                    program_declared.insert(k.clone());
                }
                library.entry(k).or_insert(v);
            }
        }
        for (name, fields) in std_placeholders {
            if !program_declared.contains(&name) && library.get(&name) == Some(&fields) {
                library.remove(&name);
            }
        }
        let crates = crate::metadata::load_external_struct_fields_by_crate(external_paths);
        Self {
            pipeline: IrPipeline::new(),
            library,
            crates,
            errors: Vec::new(),
        }
    }

    /// Start a fixed-point round: only the last round's errors are reported.
    pub(crate) fn start_round(&mut self) {
        self.errors.clear();
    }

    pub(crate) fn print_errors(&self) {
        self.errors.iter().for_each(|e| crate::neprintln!("{e}"));
    }

    /// Lower one file's analyzed functions to IR against the library registry, with the file's import aliases
    /// (`qs_get` → `wj_querystring::get`) laid over the registry and the file's field table. Its IR errors are kept
    /// under `source`.
    pub(crate) fn lower_file(
        &mut self,
        registry: &Arc<SignatureRegistry>,
        program: &Program<'static>,
        analyzed: &[AnalyzedFunction<'_>],
        source: &Path,
    ) -> IrModule {
        // Import aliases overwrite analyzer Owned stubs before IR expected types are set.
        let mut ir_reg = SignatureRegistry::layered(Arc::clone(registry));
        crate::codegen::rust::program_generation::install_program_import_alias_signatures(
            &mut ir_reg,
            program,
        );
        // `ir_reg` (the read-through) is dropped on return, before the caller writes the global registry, so that
        // write is in place instead of a full copy of the library registry per file and round.
        let pipeline = &mut self.pipeline;
        let module = with_file_field_types(&mut self.library, &self.crates, program, |fields| {
            pipeline.lower_to_ir(analyzed, &ir_reg, Some(fields))
        });
        let errors = module
            .diagnostics
            .iter()
            .filter(|d| matches!(d.severity, DiagnosticSeverity::Error));
        self.errors
            .extend(errors.map(|d| format!("[IR ERROR] {}: {}", source.display(), d.message)));
        module
    }
}

/// Whether a bare type name is a core surface type (`HashMap`, `Duration`, `Vec`).
fn is_core_surface_name(name: &str) -> bool {
    crate::ir::stdlib_tables::surface_type_name(&Type::Parameterized(name.to_string(), Vec::new()))
        .is_some()
}

/// The file's declarations, and its crate struct keys, are laid over the library table for the duration of `f` and
/// then undone, instead of copying the library table for every file (and every fixed-point round).
fn with_file_field_types<R>(
    library: &mut FieldTypes,
    crates: &CrateStructs,
    program: &Program<'static>,
    f: impl FnOnce(&FieldTypes) -> R,
) -> R {
    let local = crate::type_inference::struct_field_registry::local_struct_field_table(program);
    let mut displaced: Vec<(String, Option<HashMap<String, Type>>)> = local
        .into_iter()
        .map(|(k, v)| (k.clone(), library.insert(k, v)))
        .collect();
    // Dependency crates' structs as `{crate}::{Name}`, and a bare name as this file's imports bind it.
    for (k, update) in crate_struct_scope::file_crate_struct_updates(library, program, crates) {
        let previous = match update {
            Some(v) => library.insert(k.clone(), v),
            None => library.remove(&k),
        };
        displaced.push((k, previous));
    }
    let out = f(library);
    // Undone last-first: a key set twice gets back the value it had before either.
    for (k, previous) in displaced.into_iter().rev() {
        match previous {
            Some(v) => {
                library.insert(k, v);
            }
            None => {
                library.remove(&k);
            }
        }
    }
    out
}
