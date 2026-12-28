//! What a single-file build (a lone `main.wj` and the modules it declares) must know about the whole program to
//! decide serde derives by declaration: whether any file uses `std::json`, and every struct and enum the files
//! declare. The project build reads the same facts from its global tables (`library_multipass`).

use crate::parser::{Item, Program, Type};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

type FieldTypes = HashMap<String, HashMap<String, Type>>;

/// True when `program` imports a `std::json` path: typed JSON is then part of the program, and every type whose
/// fields can be encoded derives `Serialize`/`Deserialize` (ADR-0027).
pub(crate) fn uses_std_json(program: &Program<'_>) -> bool {
    program.items.iter().any(|item| match item {
        Item::Use { path, .. } => {
            let path_str = path.join("::");
            path_str.contains("json") && (path_str.starts_with("std::") || path_str == "std")
        }
        _ => false,
    })
}

/// Facts about every file of a single-file build.
#[derive(Default)]
pub(crate) struct ProgramShapes {
    pub uses_json: bool,
    pub struct_fields: FieldTypes,
    pub enum_variants: HashMap<String, Vec<Type>>,
}

/// The shapes of `files` (the build's modules and entry); a file that does not parse is left to the build's own
/// error report.
pub(crate) fn shapes_of(
    files: &[PathBuf],
    path: &Path,
    wj_files: &[PathBuf],
    library: bool,
    config: &crate::compiler_config::CompilerConfig,
) -> ProgramShapes {
    let mut parsed = Vec::new();
    for file in files {
        let Ok(source) = std::fs::read_to_string(file) else { continue };
        let Ok((parser, program)) = super::lone_script_modules::parse_lone_script(file, &source, path, wj_files, library, config) else { continue };
        parsed.push((parser, program));
    }
    let mut shapes = ProgramShapes { uses_json: parsed.iter().any(|(_, p)| uses_std_json(p)), ..Default::default() };
    if !shapes.uses_json {
        return shapes;
    }
    for (_, program) in &parsed {
        for (name, fields) in crate::type_inference::struct_field_registry::local_struct_field_table(program) {
            shapes.struct_fields.entry(name).or_insert(fields);
        }
    }
    // `parsed` keeps each program's parser (its arenas) alive until here
    let programs: Vec<Program<'static>> = parsed.iter().map(|(_, p)| p.clone()).collect();
    shapes.enum_variants = super::library_copy_registry::collect_global_enum_variant_types_for_library(&programs);
    shapes
}
