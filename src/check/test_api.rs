//! Entry points the test suites and tools use but no `wj` command calls (declared in docs/MODULE_MAP.toml `[library_api]`).

use crate::diagnostics::Diagnostic;
use std::path::Path;

/// `compiler_identity` of another `wj` executable (tests key entries for the binary they run).
pub fn compiler_identity_of(exe: &Path) -> String {
    super::cache::identity_of(Some(exe))
}

/// The WJ0007 diagnostics `wj check` reports for the single file at `path`, whatever else is wrong with it.
pub fn refused_moves(path: &Path) -> Vec<Diagnostic> {
    let Ok(source) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let Some(p) = super::front::parse(&path.to_string_lossy(), &source, &mut Vec::new()) else {
        return Vec::new();
    };
    let session = crate::program_analysis::ProgramAnalysis::new(super::analysis_mode());
    let analysis = session.first_pass(
        &crate::program_analysis::FileKey::new(&p.file, &p.text),
        &p.program,
    );
    let Ok(a) = &analysis.result else {
        return Vec::new();
    };
    let tables = std::sync::Arc::new(crate::ir::stdlib_tables::StdlibTables::load_or_compute());
    let module = crate::ir::IrPipeline::new()
        .with_stdlib_tables(tables.clone())
        .with_read_types()
        .lower_to_ir(&a.functions, &a.registry, None);
    super::used_after_move::run(&p, &a.functions, &module, &a.registry, &tables)
}

/// The oracle's WJ0007 diagnostics for the single file at `path`, read from its generated Rust.
pub fn predicted_moves(path: &Path) -> Vec<Diagnostic> {
    let Ok(source) = std::fs::read_to_string(path) else { return Vec::new() };
    let file = path.to_string_lossy().to_string();
    let tokens = crate::lexer::Lexer::new(&source).tokenize_with_locations();
    let Ok(program) = crate::parser::Parser::new_with_source(tokens, file.clone(), source.clone()).parse() else { return Vec::new() };
    super::moves::predict(&program, &source, &file, &crate::program_analysis::ProgramAnalysis::new(super::analysis_mode()))
}

/// Drop the installed shared analysis store (tests install their own and must leave none behind).
pub fn uninstall_shared_cache() {
    *super::shared_cache::CONFIG.lock().unwrap_or_else(|e| e.into_inner()) = None;
}
