//! What a single-file build (a lone `main.wj` and the modules it declares) must know about the whole program to
//! decide serde derives by declaration: whether any file uses `std::json`, and every struct and enum the files
//! declare, by declaring module. The project build reads the same facts from its global tables (`library_multipass`).

use crate::module_system::type_declarations::{imports_std_json, TypeDeclarations};
use crate::parser::Program;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// True when `program` imports a `std::json` path: typed JSON is then part of the program, and every type whose
/// fields can be encoded derives `Serialize`/`Deserialize` (ADR-0027).
pub(crate) fn uses_std_json(program: &Program<'_>) -> bool {
    imports_std_json(&program.items)
}

/// Facts about every file of a single-file build.
#[derive(Default)]
pub(crate) struct ProgramShapes {
    pub uses_json: bool,
    /// Every struct and enum by declaring module: a type a derive depends on is the declaration its module resolves,
    /// so two modules' `Config` are two types. Only the serde derive reads it; field typing keeps its own tables.
    pub declarations: Arc<TypeDeclarations>,
}

/// The shapes of a single-file build's programs (each with its module path, empty for the entry), each parsed once
/// by the build itself.
pub(crate) fn shapes_of<'p>(
    programs: impl Iterator<Item = (Vec<String>, &'p Program<'static>)> + Clone,
) -> ProgramShapes {
    let uses_json = programs.clone().any(|(_, program)| uses_std_json(program));
    if !uses_json {
        return ProgramShapes::default();
    }
    let mut declarations = TypeDeclarations::default();
    for (module, program) in programs {
        declarations.add_file(&module, &program.items);
    }
    ProgramShapes {
        uses_json,
        declarations: Arc::new(declarations),
    }
}

/// The declarations of a project build's own files (under `src_base`), when any file uses `std::json`.
pub(crate) fn declarations(
    sources: &[(PathBuf, String)],
    programs: &[Program<'static>],
    src_base: &Path,
) -> Option<Arc<TypeDeclarations>> {
    if !programs.iter().any(uses_std_json) {
        return None;
    }
    let mut declarations = TypeDeclarations::default();
    for ((file, _), program) in sources.iter().zip(programs) {
        if file.strip_prefix(src_base).is_ok() {
            declarations.add_file(&project_module_of(src_base, file), &program.items);
        }
    }
    Some(Arc::new(declarations))
}

/// A project file's module path; the crate root (`lib.wj`, `main.wj` directly under `src_base`) has none.
fn project_module_of(src_base: &Path, file: &Path) -> Vec<String> {
    let module =
        crate::analyzer::type_collector::wj_file_to_module_path(src_base, file).unwrap_or_default();
    match module.as_slice() {
        [root] if root == "lib" || root == "main" => Vec::new(),
        _ => module,
    }
}

/// Serde is available to a project file's generator exactly when the project uses `std::json`; its derives are then
/// decided by declaration, read in the file's module.
pub(crate) fn apply(
    codegen: &mut crate::codegen::rust::CodeGenerator<'_>,
    declarations: Option<&Arc<TypeDeclarations>>,
    src_base: &Path,
    file: &Path,
) {
    codegen.set_serde_available(declarations.is_some());
    if let Some(declarations) = declarations {
        codegen.set_type_declarations(declarations.clone(), project_module_of(src_base, file));
    }
}
