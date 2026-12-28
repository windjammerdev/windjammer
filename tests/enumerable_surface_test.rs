//! ADR-0018 feature 1: the enumerable surface is declared once (`src/stdlib_surface/enumerable.rs`); the reader-facing
//! signatures in `std/enumerable.wj` and the spec chapter must name exactly the same methods.

use windjammer::stdlib_surface::enumerable::METHODS;

#[test]
fn std_enumerable_declares_every_surface_method_and_nothing_else() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let src = std::fs::read_to_string(root.join("std/enumerable.wj")).unwrap();
    let declared: std::collections::BTreeSet<String> = src
        .lines()
        .filter_map(|l| l.trim().strip_prefix("fn "))
        .map(|r| r.split(['(', '<']).next().unwrap().to_string())
        .collect();
    let table: std::collections::BTreeSet<String> =
        METHODS.iter().map(|m| m.name.to_string()).collect();
    assert_eq!(declared, table);
}

#[test]
fn spec_chapter_mentions_every_surface_method() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let doc = std::fs::read_to_string(root.join("docs/spec/collections.md")).unwrap();
    for m in METHODS {
        assert!(
            doc.contains(&format!("`xs.{}(", m.name))
                || doc.contains(&format!("`{}`", m.name))
                || doc.contains(&format!("xs.{}()", m.name)),
            "docs/spec/collections.md does not describe `{}`",
            m.name
        );
    }
}

/// A surface method works on a list and on a lazy sequence (`xs.to_f32s()`, `xs.map(f).to_f32s()`): the inlined Rust
/// runtime defines it in both receiver traits. A method that changes its receiver in place is a list's only.
#[test]
fn runtime_defines_every_surface_method_for_lists_and_lazy_sequences() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let src = std::fs::read_to_string(root.join("crates/windjammer-runtime/src/enumerable.rs")).unwrap();
    let missing = methods_missing_from_a_receiver_trait(&src);
    assert!(missing.is_empty(), "not defined for every receiver: {missing:?}");
}

#[test]
fn a_method_defined_for_lists_only_is_reported() {
    let src = "pub trait WjIterExt: Iterator {\n    fn wj_unique(self) {}\n}\npub trait WjCollExt<T> {\n    fn wj_unique(&self) {}\n    fn wj_sorted(&self) {}\n}\n";
    let missing = methods_missing_from_a_receiver_trait(src);
    assert!(missing.contains(&"sorted: WjIterExt".to_string()), "{missing:?}");
    assert!(!missing.iter().any(|m| m.starts_with("unique:") || m == "sorted: WjCollExt"), "{missing:?}");
}

fn methods_missing_from_a_receiver_trait(src: &str) -> Vec<String> {
    let mut missing = Vec::new();
    for name in ["WjIterExt", "WjCollExt"] {
        let body = src.split(&format!("pub trait {name}")).nth(1).and_then(|rest| rest.split("\n}\n").next()).unwrap_or("");
        for m in METHODS.iter().filter(|m| !m.mutating) {
            if ![format!("fn {}(", m.rust), format!("fn {}<", m.rust)].iter().any(|head| body.contains(head)) {
                missing.push(format!("{}: {name}", m.name));
            }
        }
    }
    missing
}
