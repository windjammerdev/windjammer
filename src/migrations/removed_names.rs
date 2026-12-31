//! Spellings std no longer has, and the one canonical name each became (ADR-0039: one way, no back-compat).
//!
//! The single source is the release rule files under `migrations/` (loaded by [`super::migrations`]); this module is
//! the view of them the fix engines and diagnostics share. `wj fix` rewrites the source text with [`fix`], and
//! `wj check --fix` applies the machine-applicable edit of the diagnostic that quotes [`replacement`].
//! `assert_msg` / `assert_with_message` become the `assert(cond, "why")` intrinsic, which already takes the message.

use super::{all_rules, apply, owner_path, written, Rule, Shape};

pub use super::import_offset;

const STD_TEST: &str = "std::test::";

/// Removed `std::test` functions: (removed name, canonical name, whether a leading `&` on the first argument is
/// dropped: the removed `assert_is_*` and `assert_result_*` took a reference, the canonical ones take the value).
pub fn removed_test_fns() -> impl Iterator<Item = (&'static str, &'static str, bool)> {
    all_rules().iter().filter_map(|r| match r {
        Rule::Rename {
            from,
            to,
            drop_ref_arg,
            ..
        } if from.starts_with(STD_TEST) && to.starts_with(STD_TEST) => Some((
            &from[STD_TEST.len()..],
            &to[STD_TEST.len()..],
            *drop_ref_arg,
        )),
        _ => None,
    })
}

/// The canonical name for a removed `std::test` function, if `name` is one.
pub fn replacement(name: &str) -> Option<&'static str> {
    removed_test_fns()
        .find(|(old, _, _)| *old == name)
        .map(|(_, new, _)| new)
}

/// The canonical spelling of a method that was never one, on a parenthesised range receiver
/// (`(0..n).reversed()` -> `(0..n).rev()`); on a list the right answer depends on the type.
pub fn range_method(name: &str) -> Option<&'static str> {
    all_rules().iter().find_map(|r| match r {
        Rule::Method {
            receiver, from, to, ..
        } if receiver == "range" && from == name => Some(to.as_str()),
        _ => None,
    })
}

/// The type whose decode constructors were removed. A program that declares its own type of this name keeps its methods.
pub const STRING_DECODE_OWNER: &str = "String";

/// `String` constructors that decode bytes, removed with the interpreter builtins that backed them (ADR-0039): the one
/// bytes-to-string decode is `encoding::utf8_decode(bytes) -> Result<string, string>`. (name, machine-applicable):
/// `from_utf8` is the same strict decode (a `Rename` rule), so `wj fix` rewrites it; `from_utf8_lossy` returns a plain
/// string and replaces bad bytes, which no rewrite can preserve (a `Note` rule), so it is reported and left to the author.
fn string_decodes() -> impl Iterator<Item = (&'static str, bool)> {
    let owned = |path: &'static str| {
        owner_path(path)
            .filter(|(o, _)| *o == STRING_DECODE_OWNER)
            .map(|(_, m)| m)
    };
    all_rules().iter().filter_map(move |r| match r {
        Rule::Rename { from, .. } => owned(from).map(|m| (m, true)),
        Rule::Note {
            at,
            shape: Shape::Call,
            ..
        } => owned(at).map(|m| (m, false)),
        _ => None,
    })
}

/// The one canonical decode, as `wj fix` writes it (`encoding.utf8_decode`).
pub fn utf8_decode() -> String {
    all_rules()
        .iter()
        .find_map(|r| match r {
            Rule::Rename { from, to, .. }
                if owner_path(from).is_some_and(|(o, _)| o == STRING_DECODE_OWNER) =>
            {
                Some(written(from, to).0)
            }
            _ => None,
        })
        .expect("migrations/ rename the removed String decode")
}

/// The removed decode a call names, if any: `path` is a call's path (`String::from_utf8`) or, with `method`, the
/// receiver of a dotted call (`String.from_utf8`). Returns the table's spelling of the method.
pub fn removed_string_decode_call(path: &str, method: Option<&str>) -> Option<&'static str> {
    let m = match method {
        Some(m) if path == STRING_DECODE_OWNER => m,
        Some(_) => return None,
        None => path.strip_prefix(STRING_DECODE_OWNER)?.strip_prefix("::")?,
    };
    string_decodes()
        .find(|(name, _)| *name == m)
        .map(|(name, _)| name)
}

/// Whether `method` (as in `String::method`) is a removed decode, and if so whether `wj fix` can rewrite it.
pub fn string_decode(method: &str) -> Option<bool> {
    string_decodes()
        .find(|(m, _)| *m == method)
        .map(|(_, auto)| auto)
}

/// What every engine says of a call to the removed `String::method`.
pub fn removed_decode_message(method: &str) -> String {
    format!("cannot find function `{method}` in `String`: `String::{method}` was removed")
}

/// `wj fix`: apply every rename of every release's rules (std test functions, the `std::testing` module, `String`
/// decodes, `(range).reversed()`). Returns the new text and the number of rewrites. Idempotent; strings, chars and
/// comments are never touched.
pub fn fix(src: &str) -> (String, usize) {
    let out = apply(all_rules(), src);
    (out.text, out.rewrites)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renames_calls_and_drops_the_reference() {
        let (out, n) = fix("fn t() {\n    assert_is_ok(&r)\n    assert_gte(a, b)\n    assert_approx_f32(x, 1.0, 0.1)\n}\n");
        assert_eq!(out, "fn t() {\n    assert_ok(r)\n    assert_ge(a, b)\n    assert_approx_eq(x, 1.0, 0.1)\n}\n");
        assert_eq!(n, 3);
    }

    #[test]
    fn leaves_strings_comments_methods_and_own_definitions() {
        let src = "fn assert_approx(a: f32) {}\nfn t() {\n    // assert_gte(a, b)\n    println(\"assert_lte(\")\n    assert_approx(1.0)\n    x.assert_gte(1)\n}\n";
        assert_eq!(fix(src), (src.to_string(), 0));
    }

    #[test]
    fn module_spelling_and_range_reversed() {
        let (out, n) = fix("use std::testing\nfn t() {\n    testing::assert_with_message(a, \"m\")\n    for i in (0..n).reversed() {}\n    v.reversed()\n}\n");
        assert_eq!(out, "use std::test\nfn t() {\n    test::assert(a, \"m\")\n    for i in (0..n).rev() {}\n    v.reversed()\n}\n");
        assert_eq!(n, 4);
    }

    #[test]
    fn string_from_utf8_becomes_the_one_decode_and_gets_its_import() {
        let (out, n) = fix("// head\nuse std::fs\n\nfn t(b: Vec<u8>) {\n    match String::from_utf8(b) { Ok(s) => s, Err(_) => \"\" }\n    let t = String.from_utf8(b)\n}\n");
        assert_eq!(out, "// head\nuse std::encoding\nuse std::fs\n\nfn t(b: Vec<u8>) {\n    match encoding.utf8_decode(b) { Ok(s) => s, Err(_) => \"\" }\n    let t = encoding.utf8_decode(b)\n}\n");
        assert_eq!(n, 2);
        assert_eq!(fix(&out), (out.clone(), 0));
    }

    #[test]
    fn string_from_utf8_lossy_strings_and_comments_are_left_alone() {
        let src = "fn t() {\n    // String::from_utf8(b)\n    let m = \"String::from_utf8(b)\"\n    let l = String::from_utf8_lossy(b)\n}\n";
        assert_eq!(fix(src), (src.to_string(), 0));
    }

    /// Every rename once, and the places none may touch, through the rule files of `migrations/`. The golden was
    /// recorded with the hand-written engine they replaced; the one change since is `& &r`, which the resolver must
    /// parse (`&&r` does not) and whose second `&` is kept.
    #[test]
    fn rule_files_rewrite_byte_identically_to_the_engine_they_replaced() {
        let before = include_str!("../../tests/fixtures/removed_names/before.wj");
        let after = include_str!("../../tests/fixtures/removed_names/after.wj");
        assert_eq!(fix(before), (after.to_string(), 21));
        assert_eq!(fix(after), (after.to_string(), 0));
    }

    #[test]
    fn tables_come_from_the_rule_files() {
        assert_eq!(removed_test_fns().count(), 15);
        assert_eq!(replacement("assert_is_ok"), Some("assert_ok"));
        assert_eq!(replacement("assert_ok"), None);
        assert_eq!(range_method("reversed"), Some("rev"));
        assert_eq!(string_decode("from_utf8"), Some(true));
        assert_eq!(string_decode("from_utf8_lossy"), Some(false));
        assert_eq!(string_decode("from_bytes"), None);
        assert_eq!(
            removed_string_decode_call("String::from_utf8_lossy", None),
            Some("from_utf8_lossy")
        );
        assert_eq!(
            removed_string_decode_call("String", Some("from_utf8")),
            Some("from_utf8")
        );
        assert_eq!(utf8_decode(), "encoding.utf8_decode");
    }

    #[test]
    fn idempotent() {
        let (once, _) = fix("fn t() { assert_is_some(&x)\n assert_str_contains(s, \"a\") }\n");
        assert_eq!(fix(&once), (once.clone(), 0));
    }
}
