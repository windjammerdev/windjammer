//! The solver's struct field table for one file: a dependency crate's struct is keyed `{crate}::{Name}`, and a bare
//! `Name` means the struct the file's own imports bind it to (`type_inference::import_scope`, the rule IntInference
//! binds by). A name the file's imports leave ambiguous, or that an inline module binds to a different struct than the
//! root does, gets no bare key: the solver leaves the literal open and the import-aware per-scope inference decides.

use crate::parser::ast::types::Type;
use crate::type_inference::import_scope::{self, ImportResolver, ScopeBindings};
use std::collections::HashMap;

pub(crate) type FieldTypes = HashMap<String, HashMap<String, Type>>;
/// Dependency crate key -> the structs it declares (`metadata::load_external_struct_fields_by_crate`).
pub(crate) type CrateStructs = HashMap<String, FieldTypes>;

struct SolverImports<'a> {
    crates: &'a CrateStructs,
    fields: &'a FieldTypes,
    module: Vec<String>,
}

impl SolverImports<'_> {
    /// `crate::a::b` / `self::a` / `a::b` from this module, as a table key prefix; None for `super::` (not modeled).
    fn module_key(&self, segments: &[String]) -> Option<Vec<String>> {
        match segments.first().map(String::as_str) {
            Some("crate") => Some(segments[1..].to_vec()),
            Some("self") => Some(self.module.iter().chain(&segments[1..]).cloned().collect()),
            Some("super") => None,
            _ => Some(self.module.iter().chain(segments).cloned().collect()),
        }
    }

    fn crate_key(segment: &str) -> String {
        segment.replace('-', "_")
    }
}

impl ImportResolver for SolverImports<'_> {
    fn named(&self, path: &[String]) -> Option<String> {
        if let [krate, name] = path {
            let krate = Self::crate_key(krate);
            if self
                .crates
                .get(&krate)
                .is_some_and(|structs| structs.contains_key(name))
            {
                return Some(format!("{krate}::{name}"));
            }
        }
        // A project item imported by name: its key when the table declares it, else the written path (the name is
        // still taken, so a glob cannot bind it).
        let key = self
            .module_key(path)
            .map(|p| p.join("::"))
            .unwrap_or_else(|| path.join("::"));
        Some(key)
    }

    fn dependency_glob(&self, path: &[String]) -> Option<String> {
        let [krate, star] = path else { return None };
        let krate = Self::crate_key(krate);
        (star == "*" && self.crates.contains_key(&krate)).then_some(krate)
    }

    fn dependency_structs(&self, krate: &str) -> Vec<String> {
        self.crates
            .get(krate)
            .map(|structs| {
                structs
                    .keys()
                    .filter(|n| !n.contains("::"))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    }

    fn project_glob(&self, path: &[String]) -> Option<Vec<(String, String)>> {
        let module = self.module_key(&path[..path.len().saturating_sub(1)])?;
        if module.is_empty() {
            return None;
        }
        let prefix = format!("{}::", module.join("::"));
        let found: Vec<(String, String)> = self
            .fields
            .keys()
            .filter_map(|key| {
                let name = key.strip_prefix(&prefix)?;
                (!name.contains("::")).then(|| (name.to_string(), key.clone()))
            })
            .collect();
        // A module whose structs the table does not hold cannot be read: its names stay open, never guessed.
        (!found.is_empty()).then_some(found)
    }

    fn is_dependency(&self, root: &str) -> bool {
        self.crates.contains_key(root)
    }
}

/// What a bare `name` means in one scope: the struct it is bound to, `?` when ambiguous, the scope's own declaration,
/// or nothing.
fn meaning(scope: &ScopeBindings, declared: bool, module: &[String], name: &str) -> Option<String> {
    if declared {
        return Some(format!("local:{}::{name}", module.join("::")));
    }
    if scope.ambiguous.contains_key(name) {
        return Some("?".to_string());
    }
    scope.bound.get(name).cloned()
}

/// Give a single-file build's generator the dependency crates' structs: by bare name where the crates agree on it
/// (`metadata::load_merged_external_struct_fields`), and by crate for the solver's per-file table.
pub(crate) fn set_codegen_crate_structs(
    codegen: &mut crate::codegen::rust::CodeGenerator<'_>,
    external_paths: &HashMap<String, std::path::PathBuf>,
) {
    let bare = crate::metadata::load_merged_external_struct_fields(external_paths, None);
    if !bare.is_empty() {
        codegen.set_global_struct_field_types(bare);
    }
    codegen.set_external_crate_struct_fields(
        crate::metadata::load_external_struct_fields_by_crate(external_paths),
    );
}

/// Lay `program`'s crate struct keys over `fields` (the solver's table for this file): every crate's structs as
/// `{crate}::{Name}`, and each bare name a crate declares as the file's imports bind it.
pub(crate) fn apply_file_crate_structs(
    fields: &mut FieldTypes,
    program: &crate::parser::Program<'_>,
    crates: &CrateStructs,
) {
    for (key, value) in file_crate_struct_updates(fields, program, crates) {
        match value {
            Some(v) => {
                fields.insert(key, v);
            }
            None => {
                fields.remove(&key);
            }
        }
    }
}

/// The entries `apply_file_crate_structs` sets (`Some`) or removes (`None`), in order.
pub(crate) fn file_crate_struct_updates(
    fields: &FieldTypes,
    program: &crate::parser::Program<'_>,
    crates: &CrateStructs,
) -> Vec<(String, Option<HashMap<String, Type>>)> {
    if crates.is_empty() {
        return Vec::new();
    }
    let mut resolver = SolverImports {
        crates,
        fields,
        module: Vec::new(),
    };
    let mut scopes = Vec::new();
    for (module, items) in import_scope::file_scopes(&program.items) {
        resolver.module = module.clone();
        let declared = import_scope::declared_struct_names(items);
        scopes.push((module, import_scope::bind_scope(items, &resolver), declared));
    }
    let mut updates: Vec<(String, Option<HashMap<String, Type>>)> = Vec::new();
    for (krate, structs) in crates {
        for (name, struct_fields) in structs {
            updates.push((format!("{krate}::{name}"), Some(struct_fields.clone())));
        }
    }
    let crate_names: std::collections::BTreeSet<&String> = crates
        .values()
        .flat_map(|s| s.keys())
        .filter(|n| !n.contains("::"))
        .collect();
    for name in crate_names {
        let mut meanings = scopes
            .iter()
            .map(|(module, scope, declared)| meaning(scope, declared.contains(name), module, name));
        let root = meanings.next().flatten();
        let agreed = meanings.all(|m| m.is_none() || m == root);
        if root.as_deref().is_some_and(|m| m.starts_with("local:")) && agreed {
            continue; // the file's own struct: its local table entry stands
        }
        let bare = match root {
            Some(key) if agreed => {
                let declared_by_crate = key
                    .split_once("::")
                    .and_then(|(krate, n)| crates.get(krate).and_then(|s| s.get(n)));
                match declared_by_crate {
                    Some(f) => Some(f.clone()),
                    None => fields.get(&key).cloned(),
                }
            }
            None if agreed => continue, // not imported: the table's own entry stands
            _ => None,
        };
        updates.push((name.clone(), bare));
    }
    updates
}

#[cfg(test)]
mod tests {
    use super::*;

    fn structs(entries: &[(&str, &str, Type)]) -> CrateStructs {
        let mut out = CrateStructs::new();
        for (krate, name, ty) in entries {
            out.entry(krate.to_string())
                .or_default()
                .entry(name.to_string())
                .or_default()
                .insert("a".to_string(), ty.clone());
        }
        out
    }

    fn parse(source: &str) -> crate::parser::Program<'static> {
        let mut lexer = crate::lexer::Lexer::new(source);
        let tokens = lexer.tokenize_with_locations();
        let parser = Box::leak(Box::new(crate::parser::Parser::new(tokens)));
        parser.parse().expect("parse")
    }

    /// The solver's table for `source`, built as `attach_ir_module_if_missing` builds it.
    fn table(source: &str, crates: &CrateStructs) -> FieldTypes {
        let program = parse(source);
        let mut fields = FieldTypes::new();
        fields.extend(
            crate::type_inference::struct_field_registry::local_struct_field_table(&program),
        );
        apply_file_crate_structs(&mut fields, &program, crates);
        fields
    }

    fn a_of(fields: &FieldTypes, key: &str) -> Option<Type> {
        fields.get(key).and_then(|f| f.get("a")).cloned()
    }

    fn two_crates() -> CrateStructs {
        structs(&[
            ("vs", "Eight", Type::Custom("u8".into())),
            ("ws", "Eight", Type::Custom("u16".into())),
        ])
    }

    #[test]
    fn a_named_import_gives_the_bare_key_its_crate_in_either_order() {
        let crates = two_crates();
        let f = table("use vs::Eight\nuse ws::*\nfn main() {}\n", &crates);
        assert_eq!(a_of(&f, "Eight"), Some(Type::Custom("u8".into())));
        let f = table("use ws::Eight\nuse vs::*\nfn main() {}\n", &crates);
        assert_eq!(a_of(&f, "Eight"), Some(Type::Custom("u16".into())));
        assert_eq!(a_of(&f, "vs::Eight"), Some(Type::Custom("u8".into())));
        assert_eq!(a_of(&f, "ws::Eight"), Some(Type::Custom("u16".into())));
    }

    #[test]
    fn two_globs_of_one_name_leave_no_bare_key() {
        let f = table("use vs::*\nuse ws::*\nfn main() {}\n", &two_crates());
        assert_eq!(a_of(&f, "Eight"), None);
    }

    #[test]
    fn an_inline_module_binding_another_struct_leaves_no_bare_key() {
        let f = table(
            "use vs::*\nmod m {\n    use ws::Eight\n}\nfn main() {}\n",
            &two_crates(),
        );
        assert_eq!(a_of(&f, "Eight"), None);
        let f = table(
            "use vs::*\nmod m {\n    use vs::*\n}\nfn main() {}\n",
            &two_crates(),
        );
        assert_eq!(a_of(&f, "Eight"), Some(Type::Custom("u8".into())));
    }

    #[test]
    fn the_files_own_struct_keeps_its_bare_key() {
        let source = "use vs::*\nstruct Eight {\n    a: bool,\n}\nfn main() {}\n";
        let f = table(source, &two_crates());
        assert_eq!(a_of(&f, "Eight"), Some(Type::Bool));
    }
}
