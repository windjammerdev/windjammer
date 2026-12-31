//! A fully qualified `std::<module>::<item>` written in expression position lowers to the same Rust
//! item `use std::<module>` imports, so `std::encoding::utf8_decode(b)` compiles like
//! `use std::encoding` + `encoding::utf8_decode(b)` (and as the interpreter runs it).

use crate::codegen::rust::stdlib_method_traits::{classify_wj_std_import, WjStdImportKind};

/// Rust path for `std::<module>::<item>` when `<module>` is a Windjammer runtime module
/// (`std::encoding::utf8_decode` → `windjammer_runtime::encoding::utf8_decode`,
/// `std::csv::parse` → `windjammer_runtime::csv_mod::parse`).
///
/// `None` (keep the path as written) when the module is also a module of Rust's `std`
/// (`std::fs`, `std::cmp`: a compiled program uses those as written, `stdlib_surface::std_modules`),
/// when it has no runtime stem, or when the path names the module alone.
pub fn runtime_path_for_fq_std(path: &str) -> Option<String> {
    let rest = path.strip_prefix("std::")?;
    let (module, item) = rest.split_once("::")?;
    if item.is_empty() || crate::stdlib_surface::std_modules::is_rust(module) {
        return None;
    }
    match classify_wj_std_import(module) {
        WjStdImportKind::Runtime { rust_stem } => {
            Some(format!("windjammer_runtime::{rust_stem}::{item}"))
        }
        WjStdImportKind::RustStd | WjStdImportKind::Skip => None,
    }
}

#[cfg(test)]
mod tests {
    use super::runtime_path_for_fq_std;

    #[test]
    fn fq_std_runtime_paths_lower_to_the_runtime_item() {
        assert_eq!(
            runtime_path_for_fq_std("std::encoding::utf8_decode").as_deref(),
            Some("windjammer_runtime::encoding::utf8_decode")
        );
        assert_eq!(
            runtime_path_for_fq_std("std::math::sqrt").as_deref(),
            Some("windjammer_runtime::math::sqrt")
        );
        // Renamed stems use the runtime file stem, as `use std::csv` does.
        assert_eq!(
            runtime_path_for_fq_std("std::csv::parse").as_deref(),
            Some("windjammer_runtime::csv_mod::parse")
        );
    }

    #[test]
    fn fq_std_paths_into_rust_std_stay_as_written() {
        for path in [
            "std::cmp::max",
            "std::mem::swap",
            "std::fs::read_to_string",
            "std::collections::HashMap::new",
            "std::encoding",
            "encoding::utf8_decode",
            "std::no_such_module::f",
        ] {
            assert_eq!(runtime_path_for_fq_std(path), None, "{path}");
        }
    }
}
