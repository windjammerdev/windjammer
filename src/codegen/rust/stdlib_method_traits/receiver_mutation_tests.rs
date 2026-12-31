//! Tests for receiver mutation queries.

use super::*;
use crate::analyzer::SignatureRegistry;

#[test]
fn method_mutates_receiver_push_via_stdlib_consensus() {
    assert!(
        method_mutates_receiver("push"),
        "Vec::push / String::push are MutBorrowed in stdlib_meta"
    );
    assert!(method_mutates_receiver("insert"));
    assert!(method_mutates_receiver("clear"));
    assert!(method_mutates_receiver("take"));
}

#[test]
fn method_mutates_receiver_readonly_and_unknown_are_false() {
    assert!(!method_mutates_receiver("len"));
    assert!(!method_mutates_receiver("is_empty"));
    assert!(
        !method_mutates_receiver("totally_unknown_method_xyz"),
        "no matching signatures → conservative false"
    );
}

#[test]
fn method_mutates_receiver_replace_ambiguous_without_type() {
    // Option::replace is MutBorrowed; String::replace is Borrowed.
    assert!(
        !method_mutates_receiver("replace"),
        "unqualified consensus must not treat ambiguous replace as mutating"
    );
}

#[test]
fn method_mutates_receiver_qualified_disambiguates_replace() {
    let reg = SignatureRegistry::stdlib();
    assert!(method_mutates_receiver_qualified(
        "replace",
        Some("Option"),
        reg
    ));
    assert!(!method_mutates_receiver_qualified(
        "replace",
        Some("String"),
        reg
    ));
    assert!(method_mutates_receiver_qualified("push", Some("Vec"), reg));
    assert!(!method_mutates_receiver_qualified("len", Some("Vec"), reg));
}
