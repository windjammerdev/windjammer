#![cfg(any(
    not(any(
        feature = "parser_tests",
        feature = "analyzer_tests",
        feature = "codegen_tests",
        feature = "interpreter_tests",
        feature = "conformance_tests",
        feature = "integration_tests",
    )),
    feature = "integration_tests",
    feature = "codegen_tests",
))]

//! P3.589 / engine leftover, restated for OWN-VEC-UNUSED (docs/spec/inference.md): the owner chose that an
//! unused `Vec` parameter of user code borrows by default; owned is declared (std stub or `extern`). The
//! original intent stands: the generated call sites and formals must agree, so the code compiles and never
//! hits E0308 (`expected Vec, found &Vec` / `expected &Vec, found Vec`). `data` is discard-only here, so the
//! formal is `&Vec<u8>` and each `vec![...]` literal is passed as `&vec![...]`.

#[path = "common/integration_test_helpers.rs"]
mod integration_test_helpers;

use integration_test_helpers::MultiFileTest;

const SRC: &str = r#"
pub struct Registry {}

impl Registry {
    pub fn new() -> Registry { Registry {} }

    pub fn add(self, entity: i64, data: Vec<u8>) {
        let _ = entity
        let _ = data
    }
}

pub fn seed(reg: Registry) {
    reg.add(1, vec![0u8; 36])
    reg.add(2, vec![10u8, 0, 0, 0])
}
"#;

#[test]
fn unused_user_vec_u8_formal_borrows_and_call_site_matches() {
    let mut test = MultiFileTest::new();
    test.add_file("lib.wj", SRC);
    let map = test.compile().expect("compile");
    let rs = map.get("lib.rs").expect("lib.rs").clone();
    eprintln!("P3.589 emit:\n{rs}");
    assert!(
        rs.contains("data: &Vec<u8>"),
        "OWN-VEC-UNUSED: a discard-only user Vec formal borrows:\n{rs}"
    );
    assert!(
        rs.contains("&vec![0_u8; 36]") || rs.contains("&vec![0u8; 36]"),
        "the literal is passed by reference to the borrowed formal:\n{rs}"
    );
    assert!(
        rs.contains("add("),
        "must still emit add + vec! literal:\n{rs}"
    );
    test.cargo_check().expect("cargo-check");
}
