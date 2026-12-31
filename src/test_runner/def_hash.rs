//! Content hashes of definitions: SHA-256 of a definition's AST printed with no positions
//! (`source_map::span_free_debug`) and no doc comments. Comments and whitespace never reach the AST, so an edit to them
//! leaves every hash as it was; an edit to a signature, a body, a field or an attribute changes the hash of the
//! definition holding it.

use crate::parser::{FunctionDecl, Item};

/// The hash of a function or method declaration.
pub(crate) fn fn_hash(decl: &FunctionDecl<'_>) -> String {
    let mut decl = decl.clone();
    decl.doc_comment = None;
    digest("fn", &decl)
}

/// The hash of a declaration that is not a function (type, trait, alias, constant, static).
pub(crate) fn item_hash(item: &Item<'_>) -> String {
    let mut item = item.clone();
    match &mut item {
        Item::Function { decl, .. } => decl.doc_comment = None,
        Item::Struct { decl, .. } => {
            decl.doc_comment = None;
            decl.fields.iter_mut().for_each(|f| f.doc_comment = None);
        }
        Item::Enum { decl, .. } => {
            decl.doc_comment = None;
            decl.variants.iter_mut().for_each(|v| v.doc_comment = None);
        }
        Item::Trait { decl, .. } => {
            decl.doc_comment = None;
            decl.methods.iter_mut().for_each(|m| m.doc_comment = None);
        }
        Item::Impl { block, .. } => block
            .functions
            .iter_mut()
            .for_each(|f| f.doc_comment = None),
        Item::Macro { doc_comment, .. } => *doc_comment = None,
        _ => {}
    }
    digest("item", &item)
}

fn digest(kind: &str, node: &dyn std::fmt::Debug) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(kind.as_bytes());
    h.update([0]);
    h.update(crate::source_map::span_free_debug(node).as_bytes());
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::Program;

    fn parse(src: &str) -> Program<'static> {
        let tokens = crate::lexer::Lexer::new(src).tokenize_with_locations();
        crate::parser::Parser::new_with_source(tokens, "t.wj".into(), src.to_string())
            .parse()
            .expect("parses")
    }

    /// The hash of every top-level item, by name, in source order.
    fn hashes(src: &str) -> Vec<(String, String)> {
        parse(src)
            .items
            .iter()
            .map(|item| match item {
                Item::Function { decl, .. } => (decl.name.clone(), fn_hash(decl)),
                Item::Struct { decl, .. } => (decl.name.clone(), item_hash(item)),
                Item::Enum { decl, .. } => (decl.name.clone(), item_hash(item)),
                Item::Const { name, .. } => (name.clone(), item_hash(item)),
                other => (
                    format!("{other:?}").chars().take(12).collect(),
                    item_hash(item),
                ),
            })
            .collect()
    }

    const BASE: &str =
        "/// A point.\nstruct Point {\n    /// across\n    x: int,\n    y: int,\n}\n\n\
                        const SCALE: float = 1.5\n\n\
                        /// Twice `n`.\nfn double(n: int) -> int {\n    n * 2\n}\n";

    #[test]
    fn a_comment_or_whitespace_edit_leaves_every_hash_unchanged() {
        let edited = "// geometry\n\n\n/// A point, in the plane.\nstruct   Point {\n    /// across, in px\n    x: int, // x\n    y: int,\n}\n\
                      const SCALE: float = 1.5 // a scale\n\
                      /// Twice `n`, never negative.\n/// Second line.\nfn double(n: int) -> int {\n    // the body\n        n * 2\n}\n";
        assert_eq!(hashes(BASE), hashes(edited));
    }

    #[test]
    fn a_body_edit_changes_that_definition_only() {
        let edited = BASE.replace("n * 2", "n * 3");
        let (before, after) = (hashes(BASE), hashes(&edited));
        assert_ne!(before[2], after[2], "double's body changed");
        assert_eq!(before[..2], after[..2], "Point and SCALE did not");
    }

    #[test]
    fn a_field_signature_or_float_edit_changes_the_hash() {
        let base = hashes(BASE);
        for (edit, at) in [
            (BASE.replace("y: int", "y: float"), 0),
            (BASE.replace("1.5", "1.5000000001"), 1),
            (BASE.replace("-> int", "-> i64"), 2),
        ] {
            assert_ne!(base[at], hashes(&edit)[at], "{edit}");
        }
    }

    #[test]
    fn the_doc_comments_of_every_kind_of_item_are_left_out() {
        let of = |src: &str| item_hash(&parse(src).items[0]);
        for (plain, documented, edited) in [
            (
                "fn f() -> int { 1 }",
                "/// D\nfn f() -> int { 1 }",
                "fn f() -> int { 2 }",
            ),
            (
                "struct S { a: int }",
                "/// D\nstruct S {\n    /// d\n    a: int }",
                "struct S { b: int }",
            ),
            (
                "enum E { A, B }",
                "/// D\nenum E {\n    /// d\n    A, B }",
                "enum E { A, C }",
            ),
            (
                "trait T { fn g(self) -> int }",
                "/// D\ntrait T {\n    /// d\n    fn g(self) -> int }",
                "trait T { fn h(self) -> int }",
            ),
            (
                "impl S { fn g(self) -> int { 1 } }",
                "impl S {\n    /// d\n    fn g(self) -> int { 1 } }",
                "impl S { fn g(self) -> int { 2 } }",
            ),
            ("m!(1)", "/// D\nm!(1)", "m!(2)"),
        ] {
            assert_eq!(of(plain), of(documented), "{documented}");
            assert_ne!(of(plain), of(edited), "{edited}");
        }
    }
}
