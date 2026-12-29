//! Which declaration a bare struct literal name (`Eight { .. }`) means, by the `use` items of the scope it is
//! written in, so a struct literal's field widths come from the struct the name resolves to and never from a
//! same-named struct elsewhere in the file (`mod foo { struct Eight }` next to `use vs::Eight`).
//!
//! The scopes bind through `type_inference::import_scope::bind_scope`, the same rule IntInference and the solver's
//! field table use, so the three cannot disagree on which struct a name means.

use super::CodeGenerator;
use crate::parser::{Program, Type};
use crate::type_inference::import_scope::{self, ImportResolver, ScopeBindings};
use std::collections::HashMap;

/// Every scope's bindings, and every struct the file declares (bare name -> module-qualified keys).
#[derive(Debug, Default)]
pub(crate) struct StructLiteralScopes {
    scopes: HashMap<Vec<String>, ScopeBindings>,
    declared: HashMap<String, Vec<String>>,
}

/// The codegen's view of a `use` path: dependency crates from their metadata, project modules from this file.
struct CodegenImports<'a> {
    crates: &'a HashMap<String, HashMap<String, HashMap<String, Type>>>,
    declared: &'a HashMap<String, Vec<String>>,
    /// The scope whose `use` items are being bound (`self::` and `super::` are relative to it).
    module: &'a [String],
}

fn qualified_key(module: &[String], name: &str) -> String {
    module
        .iter()
        .map(String::as_str)
        .chain(std::iter::once(name))
        .collect::<Vec<_>>()
        .join("::")
}

impl CodegenImports<'_> {
    /// The path from the crate root: `crate::a::B` and `a::B` name the same item; `self::B` and `super::B` are
    /// relative to the scope being bound.
    fn normalized(&self, path: &[String]) -> Vec<String> {
        let mut base: Vec<String> = Vec::new();
        let mut rest = path;
        match rest.first().map(String::as_str) {
            Some("crate") => rest = &rest[1..],
            Some("self") | Some("super") => {
                base = self.module.to_vec();
                if rest[0] == "self" {
                    rest = &rest[1..];
                }
                while rest.first().map(String::as_str) == Some("super") {
                    base.pop();
                    rest = &rest[1..];
                }
            }
            _ => {}
        }
        base.extend(rest.iter().cloned());
        base
    }
}

impl ImportResolver for CodegenImports<'_> {
    fn named(&self, path: &[String]) -> Option<String> {
        Some(self.normalized(path).join("::")).filter(|k| !k.is_empty())
    }

    fn dependency_glob(&self, path: &[String]) -> Option<String> {
        match path {
            [krate, star] if star == "*" && self.crates.contains_key(krate) => Some(krate.clone()),
            _ => None,
        }
    }

    fn dependency_structs(&self, krate: &str) -> Vec<String> {
        let mut names: Vec<String> = self
            .crates
            .get(krate)
            .map(|s| s.keys().cloned().collect())
            .unwrap_or_default();
        names.sort();
        names
    }

    fn project_glob(&self, path: &[String]) -> Option<Vec<(String, String)>> {
        let module = self.normalized(&path[..path.len().saturating_sub(1)]);
        let mut found: Vec<(String, String)> = self
            .declared
            .iter()
            .flat_map(|(name, keys)| keys.iter().map(move |k| (name, k)))
            .filter(|(name, key)| **key == qualified_key(&module, name))
            .map(|(name, key)| (name.clone(), key.clone()))
            .collect();
        found.sort();
        Some(found)
    }

    fn is_dependency(&self, root: &str) -> bool {
        self.crates.contains_key(root)
    }
}

impl<'ast> CodeGenerator<'ast> {
    /// Bind every scope of `program` (the root and each inline module) before any struct literal is generated.
    pub(in crate::codegen::rust) fn bind_struct_literal_scopes(&mut self, program: &Program<'_>) {
        let file_scopes = import_scope::file_scopes(&program.items);
        let mut declared: HashMap<String, Vec<String>> = HashMap::new();
        for (module, items) in &file_scopes {
            for name in import_scope::declared_struct_names(items) {
                let key = qualified_key(module, &name);
                declared.entry(name).or_default().push(key);
            }
        }
        let crates = &self.external_crate_struct_fields;
        let scopes = file_scopes
            .iter()
            .map(|(module, items)| {
                let imports = CodegenImports {
                    crates,
                    declared: &declared,
                    module,
                };
                (module.clone(), import_scope::bind_scope(items, &imports))
            })
            .collect();
        self.struct_literal_scopes = StructLiteralScopes { scopes, declared };
    }

    /// The declared fields of the struct a literal `name { .. }` builds, by the declaration the name resolves to in
    /// the scope being generated (`current_module_path`):
    /// - a name two globs bring in is ambiguous: no fields (IntInference reports it);
    /// - a name bound to a dependency crate's struct: that crate's declared fields;
    /// - a name bound to a struct other than every same-named struct this file declares: no fields, so a homonym
    ///   never decides (the literal takes its width from inference, which binds by the same rule);
    /// - otherwise the file's field table (`lookup_struct_field_types`).
    pub(in crate::codegen::rust) fn struct_literal_field_types(
        &self,
        name: &str,
    ) -> Option<&HashMap<String, Type>> {
        if name.contains("::") {
            return self.lookup_struct_field_types(name);
        }
        let StructLiteralScopes { scopes, declared } = &self.struct_literal_scopes;
        if let Some(scope) = scopes.get(&self.current_module_path) {
            if scope.ambiguous.contains_key(name) {
                return None;
            }
            if let Some(key) = scope.bound.get(name) {
                if let Some((krate, bare)) = key
                    .split_once("::")
                    .filter(|(_, rest)| !rest.contains("::"))
                {
                    if let Some(fields) = self
                        .external_crate_struct_fields
                        .get(krate)
                        .and_then(|s| s.get(bare))
                    {
                        return Some(fields);
                    }
                }
                if declared.get(name).is_some_and(|keys| !keys.contains(key)) {
                    return None;
                }
            }
        }
        self.lookup_struct_field_types(name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    fn crates() -> HashMap<String, HashMap<String, HashMap<String, Type>>> {
        let eight = HashMap::from([("h".to_string(), Type::Custom("i32".to_string()))]);
        HashMap::from([(
            "vs".to_string(),
            HashMap::from([("Eight".to_string(), eight)]),
        )])
    }

    #[test]
    fn a_crate_glob_brings_in_the_crates_declared_structs() {
        let crates = crates();
        let declared = HashMap::from([("Eight".to_string(), s(&["foo::Eight"]))]);
        let imports = CodegenImports {
            crates: &crates,
            declared: &declared,
            module: &[],
        };
        assert_eq!(
            imports.dependency_glob(&s(&["vs", "*"])),
            Some("vs".to_string())
        );
        assert_eq!(imports.dependency_glob(&s(&["foo", "*"])), None);
        assert_eq!(imports.dependency_structs("vs"), s(&["Eight"]));
        assert!(imports.is_dependency("vs") && !imports.is_dependency("foo"));
    }

    #[test]
    fn a_project_glob_brings_in_only_that_modules_structs() {
        let crates = crates();
        let declared = HashMap::from([("Eight".to_string(), s(&["foo::Eight", "bar::Eight"]))]);
        let imports = CodegenImports {
            crates: &crates,
            declared: &declared,
            module: &[],
        };
        assert_eq!(
            imports.project_glob(&s(&["crate", "foo", "*"])),
            Some(vec![("Eight".to_string(), "foo::Eight".to_string())])
        );
        assert_eq!(imports.project_glob(&s(&["baz", "*"])), Some(vec![]));
        assert_eq!(
            imports.named(&s(&["crate", "foo", "Eight"])),
            Some("foo::Eight".to_string())
        );
    }

    #[test]
    fn self_and_super_paths_resolve_from_the_scope_being_bound() {
        let crates = crates();
        let declared = HashMap::from([("Eight".to_string(), s(&["Eight", "m::n::Eight"]))]);
        let module = s(&["m", "n"]);
        let imports = CodegenImports {
            crates: &crates,
            declared: &declared,
            module: &module,
        };
        assert_eq!(
            imports.named(&s(&["super", "super", "Eight"])),
            Some("Eight".to_string())
        );
        assert_eq!(
            imports.named(&s(&["self", "Eight"])),
            Some("m::n::Eight".to_string())
        );
        assert_eq!(
            imports.named(&s(&["super", "Eight"])),
            Some("m::Eight".to_string())
        );
        assert_eq!(
            imports.project_glob(&s(&["self", "*"])),
            Some(vec![("Eight".to_string(), "m::n::Eight".to_string())])
        );
    }
}
