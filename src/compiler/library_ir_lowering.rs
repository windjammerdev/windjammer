//! A library build's per-file IR lowering: each file is lowered with the library's struct fields, the file's own
//! declarations winning over a homonym elsewhere, and dependency crates' structs bound by the file's imports
//! (`crate_struct_scope`).

use super::crate_struct_scope::{self, CrateStructs, FieldTypes};
use crate::analyzer::{AnalyzedFunction, SignatureRegistry};
use crate::ir::pipeline::DiagnosticSeverity;
use crate::ir::{IrModule, IrPipeline};
use crate::parser::ast::types::Type;
use crate::parser::Program;
use std::collections::HashMap;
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
    pub(crate) fn new(
        global: &FieldTypes,
        programs: &[Program<'static>],
        external_paths: &HashMap<String, PathBuf>,
    ) -> Self {
        let mut library = global.clone();
        for p in programs {
            for (k, v) in crate::type_inference::struct_field_registry::local_struct_field_table(p)
            {
                library.entry(k).or_insert(v);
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
