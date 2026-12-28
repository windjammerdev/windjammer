//! The stdlib `const string` names, scanned from the embedded `std/*.wj`.
//!
//! Lives in the analyzer layer because both `codegen` (a fresh scan for builds) and `program_analysis` (one scan per
//! `wj check` session) read it, and neither may import the other.

/// `pub const FOO: string` names from `std/*.wj` (e.g. `mime::APPLICATION_JSON`).
///
/// A scan reads the whole embedded stdlib, so a caller that generates many files (the `wj check` session) scans
/// once and shares the set through `CodeGenerator::set_stdlib_string_consts`; `None` when the stdlib cannot be materialized.
pub fn scan_stdlib_string_const_names() -> Option<std::collections::HashSet<String>> {
    use std::collections::HashSet;
    use std::path::Path;

    let mut names = HashSet::new();
    let std_dir =
        crate::embedded_assets::materialize_or_warn(crate::embedded_assets::Asset::StdWj)?;

    fn scan_file(path: &Path, names: &mut HashSet<String>) {
        let Ok(content) = std::fs::read_to_string(path) else {
            return;
        };
        for line in content.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with("//") {
                continue;
            }
            let Some(rest) = trimmed
                .strip_prefix("pub const ")
                .or_else(|| trimmed.strip_prefix("const "))
            else {
                continue;
            };
            let Some((name, ty_part)) = rest.split_once(':') else {
                continue;
            };
            let name = name.trim();
            let ty_part = ty_part.trim();
            if ty_part.starts_with("string") && !name.is_empty() {
                names.insert(name.to_string());
            }
        }
    }

    fn scan_dir(dir: &Path, names: &mut HashSet<String>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                let mod_wj = path.join("mod.wj");
                if mod_wj.is_file() {
                    scan_file(&mod_wj, names);
                }
            } else if path.extension().and_then(|s| s.to_str()) == Some("wj") {
                scan_file(&path, names);
            }
        }
    }

    scan_dir(&std_dir, &mut names);
    Some(names)
}
