//! What a single-file build (a lone `main.wj` and the modules it declares) must know about the whole program to
//! decide serde derives by declaration: whether any file uses `std::json`, and every struct and enum the files
//! declare. The project build reads the same facts from its global tables (`library_multipass`).

use crate::parser::{Item, Program, Type};
use std::collections::HashMap;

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

/// The shapes of a single-file build's programs (its modules and entry), each parsed once by the build itself.
pub(crate) fn shapes_of<'p>(
    programs: impl Iterator<Item = &'p Program<'static>> + Clone,
) -> ProgramShapes {
    let mut shapes = ProgramShapes {
        uses_json: programs.clone().any(uses_std_json),
        ..Default::default()
    };
    if !shapes.uses_json {
        return shapes;
    }
    for program in programs.clone() {
        for (name, fields) in
            crate::type_inference::struct_field_registry::local_struct_field_table(program)
        {
            shapes.struct_fields.entry(name).or_insert(fields);
        }
    }
    let programs: Vec<Program<'static>> = programs.cloned().collect();
    shapes.enum_variants =
        super::library_copy_registry::collect_global_enum_variant_types_for_library(&programs);
    shapes
}
