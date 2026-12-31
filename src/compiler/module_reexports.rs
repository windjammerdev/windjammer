//! The library build's `pub use` re-export table, and the re-export keys of the library field table: a struct
//! literal written through a re-export (`ffi::GpuVertex`) finds its field types (IR solver, numeric inference).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// The `pub use` re-exports of every module (declaring module -> exported name -> struct key), with every
/// re-exported struct also keyed under its re-export paths in the library field table
/// (`register_reexport_struct_aliases`).
pub(super) fn collect_module_reexports(
    sources: &[(PathBuf, String)],
    parsed_programs: &[crate::parser::Program<'static>],
    src_base: &Path,
    global_struct_fields: &mut std::sync::Arc<HashMap<String, HashMap<String, crate::parser::ast::types::Type>>>,
    struct_defining_module_paths: &HashMap<String, Vec<Vec<String>>>,
) -> HashMap<String, HashMap<String, String>> {
    // Collect `pub use` re-exports from every file first so `use super::*` / `use crate::...::*`
    // can resolve struct field types (glob has no explicit type path).
    let mut module_re_exports: HashMap<String, HashMap<String, String>> = HashMap::new();
    for (i, (file, _source)) in sources.iter().enumerate() {
        let program = &parsed_programs[i];
        let file_module = crate::analyzer::type_collector::wj_file_to_module_path(src_base, file)
            .unwrap_or_default();
        crate::type_inference::struct_field_registry::merge_module_reexports_from_items(
            &program.items,
            &file_module,
            global_struct_fields,
            struct_defining_module_paths,
            &mut module_re_exports,
        );
        if crate::type_inference::struct_field_registry::debug_struct_import_trace()
            && file.to_string_lossy().contains("dialogue")
        {
            crate::neprintln!(
                "=== WJ_DEBUG: file={} file_module_path={:?}",
                file.display(),
                file_module
            );
        }
    }

    // A struct literal written through a re-export (`ffi::GpuVertex`) finds its fields (IR solver, numeric inference).
    crate::type_inference::struct_field_registry::register_reexport_struct_aliases(
        std::sync::Arc::make_mut(global_struct_fields),
        &module_re_exports,
        struct_defining_module_paths,
    );

    if crate::type_inference::struct_field_registry::debug_struct_import_trace() {
        crate::neprintln!("=== GLOBAL MODULE_RE_EXPORTS (post pre-pass) ===");
        let mut mods: Vec<_> = module_re_exports.keys().cloned().collect();
        mods.sort();
        for m in &mods {
            if !m.contains("dialogue") && !m.is_empty() {
                continue;
            }
            let exports = &module_re_exports[m];
            crate::neprintln!("  module {:?}: {} exports", m, exports.len());
            for (name, key) in exports {
                if name.contains("Dialogue") {
                    crate::neprintln!("    {} → {}", name, key);
                }
            }
        }
    }
    module_re_exports
}

/// Every module's public type namespace, as a glob of it (`use crate::a::*`) binds it, decided by declaration:
/// module key (`a`) -> bound name -> declaring key (`a::w::Weight`). A module offers the `pub` structs, enums and
/// type aliases it declares, the names its `pub use` lines re-export (`pub use w::Weight`, an `as` rename, a braced
/// list), and what its `pub use m::*` globs bring in. A re-export is followed to the module that declares the type,
/// through further re-exports; one that reaches no `pub` declaration binds nothing. Covers every type kind (a
/// fieldless enum has no field table, so the struct re-export table never sees it). Inline `mod` blocks are not
/// followed.
pub(super) fn collect_module_type_exports(
    sources: &[(PathBuf, String)],
    parsed_programs: &[crate::parser::Program<'static>],
    src_base: &Path,
) -> HashMap<String, HashMap<String, String>> {
    let mut table = TypeExportTable::default();
    for (i, (file, _)) in sources.iter().enumerate() {
        let Some(module) = crate::analyzer::type_collector::wj_file_to_module_path(src_base, file) else {
            continue;
        };
        table.add_file(&module, &parsed_programs[i]);
    }
    table.resolve_all()
}

/// A `pub use` edge of a module: the name it binds (`None` for a glob) and the path it names.
type PubUse = (Option<String>, Vec<String>);

#[derive(Default)]
struct TypeExportTable {
    /// `(module, name)` of every `pub` struct, enum and type alias a file declares at its top level.
    declared: std::collections::HashSet<(Vec<String>, String)>,
    pub_uses: HashMap<Vec<String>, Vec<PubUse>>,
}

/// Re-export chains longer than this are cut (a cycle of `pub use` globs ends here, as rustc reports it).
const MAX_REEXPORT_DEPTH: usize = 8;

impl TypeExportTable {
    fn add_file(&mut self, module: &[String], program: &crate::parser::Program<'_>) {
        use crate::parser::Item;
        let edges = self.pub_uses.entry(module.to_vec()).or_default();
        for item in &program.items {
            match item {
                Item::Struct { decl, .. } if decl.is_pub => {
                    self.declared.insert((module.to_vec(), decl.name.clone()));
                }
                Item::Enum { decl, .. } if decl.is_pub => {
                    self.declared.insert((module.to_vec(), decl.name.clone()));
                }
                Item::TypeAlias { name, is_pub: true, .. } => {
                    self.declared.insert((module.to_vec(), name.clone()));
                }
                Item::Use { path, alias, is_pub: true, .. } => edges.extend(pub_use_edges(path, alias)),
                _ => {}
            }
        }
    }

    /// The declaring key `name` denotes in `module`'s public namespace, or `None`.
    fn export_of(&self, module: &[String], name: &str, depth: usize) -> Option<String> {
        if self.declared.contains(&(module.to_vec(), name.to_string())) {
            return Some(crate::type_inference::struct_field_registry::qualify_struct_key(module, name));
        }
        if depth >= MAX_REEXPORT_DEPTH {
            return None;
        }
        let candidates = crate::type_inference::struct_field_registry::use_prefix_module_candidates;
        for (bound, target) in self.pub_uses.get(module)? {
            let (prefix, wanted) = match bound {
                Some(b) if b == name => (&target[..target.len() - 1], target.last()?.as_str()),
                Some(_) => continue,
                None => (&target[..], name),
            };
            for m in candidates(prefix, module) {
                if let Some(key) = self.export_of(&m, wanted, depth + 1) {
                    return Some(key);
                }
            }
        }
        None
    }

    /// The names `module`'s public namespace may bind (resolved by `export_of`).
    fn exported_names(&self, module: &[String], depth: usize, out: &mut std::collections::BTreeSet<String>) {
        out.extend(self.declared.iter().filter(|(m, _)| m == module).map(|(_, n)| n.clone()));
        let Some(edges) = self.pub_uses.get(module) else {
            return;
        };
        for (bound, target) in edges {
            match bound {
                Some(b) => {
                    out.insert(b.clone());
                }
                None if depth < MAX_REEXPORT_DEPTH => {
                    let candidates = crate::type_inference::struct_field_registry::use_prefix_module_candidates;
                    for m in candidates(target, module) {
                        self.exported_names(&m, depth + 1, out);
                    }
                }
                None => {}
            }
        }
    }

    fn resolve_all(&self) -> HashMap<String, HashMap<String, String>> {
        let mut modules: std::collections::BTreeSet<Vec<String>> = self.pub_uses.keys().cloned().collect();
        modules.extend(self.declared.iter().map(|(m, _)| m.clone()));
        let mut out: HashMap<String, HashMap<String, String>> = HashMap::new();
        for module in modules {
            let mut names = std::collections::BTreeSet::new();
            self.exported_names(&module, 0, &mut names);
            let exports: HashMap<String, String> = names
                .into_iter()
                .filter_map(|n| self.export_of(&module, &n, 0).map(|key| (n, key)))
                .collect();
            if !exports.is_empty() {
                out.insert(module.join("::"), exports);
            }
        }
        out
    }
}

/// The edges one `pub use` item declares: `pub use w::Weight` -> (`Weight`, `w::Weight`), `pub use w::Weight as W`
/// -> (`W`, ..), `pub use w::{A, B}` -> one edge each, `pub use w::*` -> (`None`, `w`).
fn pub_use_edges(path: &[String], alias: &Option<String>) -> Vec<PubUse> {
    let segs = |s: &str| -> Vec<String> { s.split("::").filter(|x| !x.is_empty()).map(str::to_string).collect() };
    if let [single] = path {
        if let Some((prefix, rest)) = single.split_once("::{") {
            let prefix = segs(prefix);
            return rest
                .trim_end_matches('}')
                .split(',')
                .map(str::trim)
                .filter(|n| !n.is_empty() && *n != "self")
                .map(|n| {
                    let mut target = prefix.clone();
                    if n == "*" {
                        return (None, target);
                    }
                    target.push(n.to_string());
                    (Some(n.to_string()), target)
                })
                .collect();
        }
    }
    let mut target: Vec<String> = path.iter().flat_map(|s| segs(s)).collect();
    match target.last().map(String::as_str) {
        None => Vec::new(),
        Some("*") => {
            target.pop();
            vec![(None, target)]
        }
        Some(last) => {
            let bound = alias.clone().unwrap_or_else(|| last.to_string());
            vec![(Some(bound), target)]
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edges(path: &[&str], alias: Option<&str>) -> Vec<PubUse> {
        let path: Vec<String> = path.iter().map(|s| s.to_string()).collect();
        pub_use_edges(&path, &alias.map(str::to_string))
    }

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn pub_use_edges_cover_named_renamed_braced_and_glob() {
        assert_eq!(edges(&["w", "Weight"], None), vec![(Some(String::from("Weight")), s(&["w", "Weight"]))]);
        assert_eq!(edges(&["w", "Weight"], Some("W")), vec![(Some(String::from("W")), s(&["w", "Weight"]))]);
        assert_eq!(edges(&["w", "*"], None), vec![(None, s(&["w"]))]);
        assert_eq!(
            edges(&["w::{A, B}"], None),
            vec![(Some(String::from("A")), s(&["w", "A"])), (Some(String::from("B")), s(&["w", "B"]))]
        );
    }

    /// `a` declares `mod w` (private) and `pub use w::Weight`: the glob `a::*` binds `Weight` to its declaration;
    /// a type `a` neither declares `pub` nor re-exports is not bound.
    #[test]
    fn a_re_export_through_a_private_module_binds_by_declaration() {
        let mut t = TypeExportTable::default();
        t.declared.insert((s(&["a", "w"]), "Weight".into()));
        t.declared.insert((s(&["a", "w"]), "Hidden".into()));
        t.pub_uses.insert(s(&["a"]), edges(&["w", "Weight"], None));
        t.pub_uses.insert(s(&["p"]), edges(&["crate", "a", "*"], None));
        let all = t.resolve_all();
        assert_eq!(all["a"].get("Weight").map(String::as_str), Some("a::w::Weight"));
        assert!(!all["a"].contains_key("Hidden"));
        // a glob re-export of `a` passes the re-export on
        assert_eq!(all["p"].get("Weight").map(String::as_str), Some("a::w::Weight"));
    }

    #[test]
    fn a_glob_cycle_terminates() {
        let mut t = TypeExportTable::default();
        t.pub_uses.insert(s(&["a"]), edges(&["crate", "b", "*"], None));
        t.pub_uses.insert(s(&["b"]), edges(&["crate", "a", "*"], None));
        assert!(t.resolve_all().is_empty());
    }
}
