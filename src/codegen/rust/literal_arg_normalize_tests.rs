//! `normalize_owned_string_producer_for_str_ref_param`: a text literal for a `&str` formal is the bare literal.
//! (An `extern fn` text literal never reaches it: see `tests/extern_text_literal_arg_test.rs`.)

use super::normalize_owned_string_producer_for_str_ref_param;
use crate::parser::{Expression, Literal};
use crate::test_utils::test_alloc_expr;

fn literal_arg<'a>(text: &str) -> &'a Expression<'a> {
    test_alloc_expr(Expression::Literal {
        value: Literal::String(text.into()),
        location: None,
    })
}

#[test]
fn an_ordinary_text_literal_for_a_str_formal_is_the_bare_literal() {
    for wrapped in [
        "&String::from(\"hello\")",
        "\"hello\".to_string()",
        "&\"hello\".to_string()",
        "String::from(\"hello\").clone()",
    ] {
        let mut arg_str = wrapped.to_string();
        normalize_owned_string_producer_for_str_ref_param(literal_arg("hello"), &mut arg_str);
        assert_eq!(arg_str, "\"hello\"", "from {wrapped}");
    }
}
