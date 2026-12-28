//! The solver's struct field table for one file: a dependency crate's struct is keyed `{crate}::{Name}`, and a bare
//! `Name` means the struct the file's root scope binds it to (`type_inference::import_scope`, the rule IntInference
//! binds by). An inline module that binds the name to another struct (its own `struct`, another crate's by `use`)
//! gets that struct under its scoped key (`import_scope::scoped_struct_key`), which the solver reads in place of the
//! bare name for code written there (`import_scope::module_struct_view`), so each literal, field read and receiver is
//! typed from the declaration in scope where it is written. A name the root
//! leaves ambiguous gets no bare key; one an inline module leaves ambiguous gets an empty scoped entry: the solver
//! leaves those literals open and the import-aware per-scope inference decides (or refuses them).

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

/// The declared fields of what `meaning` names: the scope's own struct, a dependency crate's struct, or a project
/// struct the table holds; None when ambiguous (`?`) or unknown.
fn scope_fields<'f>(
    meaning: &str,
    fields: &'f FieldTypes,
    crates: &'f CrateStructs,
) -> Option<&'f HashMap<String, Type>> {
    if let Some(local) = meaning.strip_prefix("local:") {
        return fields.get(local.strip_prefix("::").unwrap_or(local));
    }
    let by_crate = meaning
        .split_once("::")
        .and_then(|(krate, n)| crates.get(krate).and_then(|s| s.get(n)));
    by_crate.or_else(|| fields.get(meaning))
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
        let mut meanings = scopes.iter().map(|(module, scope, declared)| {
            (
                module,
                meaning(scope, declared.contains(name), module, name),
            )
        });
        let root = meanings.next().and_then(|(_, m)| m);
        // An inline module that binds the name to another struct (its own, another crate's, or none it can tell
        // apart) gets its own scoped key, so a literal there never takes the root's struct, nor the root's literal
        // the module's.
        for (module, m) in meanings {
            let Some(m) = m.filter(|m| Some(m) != root.as_ref()) else {
                continue; // not bound there (Rust gives the module no `Eight`), or bound as at the root
            };
            let scoped = scope_fields(&m, fields, crates)
                .cloned()
                .unwrap_or_default();
            updates.push((import_scope::scoped_struct_key(module, name), Some(scoped)));
        }
        match root {
            Some(m) if m.starts_with("local:") => {} // the file's own struct: its local table entry stands
            Some(m) => updates.push((name.clone(), scope_fields(&m, fields, crates).cloned())),
            None => {} // not imported at the root: the table's own entry stands
        }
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
    fn an_inline_module_binding_another_struct_gets_its_own_scoped_key() {
        let f = table(
            "use vs::*\nmod m {\n    use ws::Eight\n}\nfn main() {}\n",
            &two_crates(),
        );
        let m = import_scope::scoped_struct_key(&["m".to_string()], "Eight");
        assert_eq!(a_of(&f, "Eight"), Some(Type::Custom("u8".into())));
        assert_eq!(a_of(&f, &m), Some(Type::Custom("u16".into())));
        let f = table(
            "use vs::*\nmod m {\n    use vs::*\n}\nfn main() {}\n",
            &two_crates(),
        );
        assert_eq!(a_of(&f, "Eight"), Some(Type::Custom("u8".into())));
        assert!(!f.contains_key(&m), "bound as at the root: no scoped key");
    }

    #[test]
    fn a_crate_glob_at_the_root_is_not_displaced_by_a_modules_own_struct() {
        let source = "use vs::*\nmod foo {\n    pub struct Eight {\n        a: bool,\n    }\n}\nfn main() {}\n";
        let f = table(source, &two_crates());
        let foo = import_scope::scoped_struct_key(&["foo".to_string()], "Eight");
        assert_eq!(a_of(&f, "Eight"), Some(Type::Custom("u8".into())));
        assert_eq!(a_of(&f, &foo), Some(Type::Bool));
        assert_eq!(a_of(&f, "foo::Eight"), Some(Type::Bool));
    }

    #[test]
    fn a_scoped_key_never_joins_a_suffix_lookup_of_the_bare_name() {
        let source =
            "mod foo {\n    pub struct Eight {\n        a: bool,\n    }\n}\nfn main() {}\n";
        let f = table(source, &two_crates());
        let foo = import_scope::scoped_struct_key(&["foo".to_string()], "Eight");
        assert_eq!(a_of(&f, &foo), Some(Type::Bool));
        let (imported, defining) = (HashMap::new(), HashMap::new());
        let lookup = |table: &FieldTypes| {
            crate::type_inference::struct_field_registry::lookup_struct_field_map(
                table, "Eight", &imported, &defining,
            )
            .and_then(|m| m.get("a"))
            .cloned()
        };
        // The project's own `foo::Eight` beside the scoped key: the scoped key is no second suffix candidate.
        let crates = two_crates();
        let project: FieldTypes = f
            .iter()
            .filter(|(key, _)| {
                !key.split_once("::")
                    .is_some_and(|(root, _)| crates.contains_key(root))
            })
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        assert!(project.contains_key(&foo));
        assert_eq!(lookup(&project), Some(Type::Bool));
        // With the crates' `vs::Eight` and `ws::Eight` (declared, never imported here), a bare `Eight` outside `foo`
        // is three declarations: none is guessed. Inside `foo`, its module view reads foo's declaration.
        assert_eq!(lookup(&f), None);
        let view = import_scope::module_struct_view(&f, &["foo".to_string()])
            .expect("foo has a scoped entry");
        assert_eq!(a_of(&view, "Eight"), Some(Type::Bool));
    }

    #[test]
    fn a_module_view_reads_the_scoped_entry_for_every_bare_lookup() {
        let f = table(
            "use vs::*\nmod m {\n    use ws::Eight\n    mod n {\n        fn g() {}\n    }\n}\nfn main() {}\n",
            &two_crates(),
        );
        let m =
            import_scope::module_struct_view(&f, &["m".to_string()]).expect("m binds ws's Eight");
        assert_eq!(a_of(&m, "Eight"), Some(Type::Custom("u16".into())));
        let (imported, defining) = (HashMap::new(), HashMap::new());
        let found = crate::type_inference::struct_field_registry::lookup_struct_field_map(
            &m, "Eight", &imported, &defining,
        );
        assert_eq!(
            found.and_then(|e| e.get("a")).cloned(),
            Some(Type::Custom("u16".into()))
        );
        assert_eq!(
            import_scope::module_struct_view(&f, &[]),
            None,
            "the root reads the table as is"
        );
        let nested = ["m".to_string(), "n".to_string()];
        assert_eq!(
            import_scope::module_struct_view(&f, &nested),
            None,
            "m's entry is not n's"
        );
    }

    #[test]
    fn a_module_two_globs_leave_ambiguous_gets_an_empty_scoped_entry() {
        let f = table(
            "use vs::*\nmod m {\n    use vs::*\n    use ws::*\n}\nfn main() {}\n",
            &two_crates(),
        );
        let m = import_scope::scoped_struct_key(&["m".to_string()], "Eight");
        assert_eq!(a_of(&f, "Eight"), Some(Type::Custom("u8".into())));
        assert_eq!(f.get(&m), Some(&HashMap::new()));
    }

    #[test]
    fn the_files_own_struct_keeps_its_bare_key() {
        let source = "use vs::*\nstruct Eight {\n    a: bool,\n}\nfn main() {}\n";
        let f = table(source, &two_crates());
        assert_eq!(a_of(&f, "Eight"), Some(Type::Bool));
    }
}
