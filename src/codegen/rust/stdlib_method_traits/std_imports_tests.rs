//! Tests for runtime std import and module path emission.

use super::*;
use crate::parser::Expression;

#[test]
fn runtime_std_glob_imports_renamed_stem_items() {
    assert_eq!(
        format_runtime_std_use("log::*", "log_mod", None),
        "use windjammer_runtime::log_mod::*;\n"
    );
    assert_eq!(
        format_runtime_std_use("csv::*", "csv_mod", None),
        "use windjammer_runtime::csv_mod::*;\n"
    );
    assert_eq!(
        format_runtime_std_use("http::*", "http", None),
        "use windjammer_runtime::http::*;\n"
    );
    assert_eq!(
        format_runtime_std_use("log::info", "log_mod", None),
        "use windjammer_runtime::log_mod::info;\n"
    );
    let bare = format_runtime_std_use("log", "log_mod", None);
    assert!(
        bare.contains("use windjammer_runtime::log_mod as log;"),
        "bare std::log must still alias the module: {bare}"
    );
    assert!(!bare.contains("log_mod::*;"));
}

#[test]
fn module_qualified_method_name_prefers_stdlib_key_for_lowercase_module() {
    use crate::parser::Expression;
    let json = Expression::Identifier {
        name: "json".into(),
        location: None,
    };
    assert_eq!(
        module_qualified_method_name(None, &json, "is_array", |_| false),
        "json::is_array",
        "stdlib baseline key must win even when import tracking is unavailable"
    );
    let local = Expression::Identifier {
        name: "server".into(),
        location: None,
    };
    // No stdlib `server::is_array` — stay bare (do not invent module paths).
    assert_eq!(
        module_qualified_method_name(None, &local, "is_array", |_| false),
        "is_array"
    );
}

#[test]
fn format_runtime_std_use_never_aliases_async_keyword() {
    let item = format_runtime_std_use("async_runtime::sleep_ms_blocking", "async_runtime", None);
    assert_eq!(
        item,
        "use windjammer_runtime::async_runtime::sleep_ms_blocking;\n"
    );
    let bare = format_runtime_std_use("async_runtime", "async_runtime", None);
    assert!(
        !bare.contains(" as async"),
        "must not alias async_runtime as Rust keyword async; got {bare}"
    );
    assert!(
        bare.contains("async_runtime::*"),
        "keyword stem must glob so item names stay in scope; got {bare}"
    );
}

#[test]
fn format_runtime_std_use_still_aliases_log_mod() {
    let bare = format_runtime_std_use("log", "log_mod", None);
    assert!(
        bare.contains("use windjammer_runtime::log_mod as log;"),
        "non-keyword _mod stems still alias; got {bare}"
    );
}

#[test]
fn a_runtime_file_is_renamed_by_its_declaration_only() {
    // `csv_mod` is declared to be `std::csv`; a stem that only looks like one keeps its name
    assert!(format_runtime_std_use("csv", "csv_mod", None).contains("csv_mod as csv;"));
    for stem in ["blend_mod", "wasm_runtime"] {
        assert!(
            format_runtime_std_use(stem, stem, None)
                .contains(&format!("use windjammer_runtime::{stem};\n")),
            "{stem}"
        );
    }
}
