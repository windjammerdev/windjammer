//! `std::…` import paths → Rust `use` output (including runtime remapping).

use crate::codegen::rust::std_item_names::imported_rust_path;
use crate::codegen::rust::CodeGenerator;

impl CodeGenerator<'_> {
    /// The lines of a `use std::..` item. A `pub use std::fs` re-exports the module; the runtime types imported along with
    /// it stay private.
    pub(super) fn generate_std_use(&self, full_path: &str, alias: Option<&str>, is_pub: bool) -> Option<String> {
        let out = self.try_generate_std_import_use(full_path, alias)?;
        Some(if is_pub && out.starts_with("use ") { format!("pub {out}") } else { out })
    }

    /// If `full_path` is a Windjammer `std::` / `std.` import, returns the generated `use` line(s).
    /// Otherwise returns [`None`] so the caller can continue with other rules.
    pub(in crate::codegen::rust) fn try_generate_std_import_use(
        &self,
        full_path: &str,
        alias: Option<&str>,
    ) -> Option<String> {
        if !(full_path.starts_with("std::") || full_path.starts_with("std.")) {
            return None;
        }

        // Normalize to use :: separator
        let normalized = full_path.replace('.', "::");
        let module_name = normalized.strip_prefix("std::").unwrap();

        // Strip glob suffix if present for checking
        let module_base = module_name.strip_suffix("::*").unwrap_or(module_name);

        // Windjammer stdlib `Map` → Rust HashMap (standalone crates have no windjammer_runtime::map).
        if module_base == "map" || module_base.starts_with("map::") {
            let Some(ty) = module_name.strip_prefix("map::") else {
                return Some(String::new());
            };
            if module_name != module_base {
                return Some("use std::collections::*;\n".to_string());
            }
            let rust = imported_rust_path(&normalized);
            let name = alias.unwrap_or(ty);
            let renamed = if rust.ends_with(&format!("::{name}")) {
                String::new()
            } else {
                format!(" as {name}")
            };
            return Some(format!("use {rust}{renamed};\n"));
        }

        let kind = crate::codegen::rust::stdlib_method_traits::classify_wj_std_import(module_base);
        match kind {
            crate::codegen::rust::stdlib_method_traits::WjStdImportKind::Skip => {
                Some(String::new())
            }
            crate::codegen::rust::stdlib_method_traits::WjStdImportKind::RustStd => {
                if let Some(alias_name) = alias {
                    return Some(format!("use std::{} as {};\n", module_name, alias_name));
                }
                Some(format!("use std::{};\n", module_name))
            }
            crate::codegen::rust::stdlib_method_traits::WjStdImportKind::Runtime { rust_stem } => {
                let plain = crate::codegen::rust::stdlib_method_traits::format_runtime_std_use(
                    module_name,
                    &rust_stem,
                    None,
                );
                let uses = match alias {
                    None => plain,
                    Some(name) => {
                        let rust = imported_rust_path(&normalized);
                        let mut uses = format!("use {rust} as {name};\n");
                        if self.std_item_names.alias_brings_types(module_name, name) {
                            uses.extend(plain.lines().skip(1).map(|types| format!("{types}\n")));
                        }
                        uses
                    }
                };
                Some(self.skip_user_shadowed_runtime_type_uses(&uses))
            }
        }
    }
}
