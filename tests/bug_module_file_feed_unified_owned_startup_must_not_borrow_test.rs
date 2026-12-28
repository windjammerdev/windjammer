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
))]

//! Regression: a call into a sibling module file passes each argument the way that file's formal takes it.

#[path = "common/integration_test_helpers.rs"]
mod integration_test_helpers;

use integration_test_helpers::MultiFileTest;

const MOD: &str = r#"
pub mod serve
pub mod feed
"#;

const SERVE: &str = r#"
pub struct ServeState {
    pub phase: int,
}

pub fn on_startup(state: ServeState, startup: Vec<int>) -> ServeState {
    let _ = startup.len()
    ServeState { phase: state.phase + 1 }
}

pub fn encode_startup(user: string, db: string) -> Vec<int> {
    let _ = user.len() + db.len()
    Vec::new()
}
"#;

const FEED: &str = r#"
use crate::serve::ServeState
use crate::serve::on_startup
use crate::serve::encode_startup

pub fn feed_unified(state: ServeState) -> ServeState {
    on_startup(state.clone(), encode_startup("db", "db"))
}
"#;

fn fixture() -> MultiFileTest {
    let mut test = MultiFileTest::new();
    test.add_file("mod.wj", MOD);
    test.add_file("serve.wj", SERVE);
    test.add_file("feed.wj", FEED);
    test
}

#[test]
fn module_file_call_matches_a_by_value_and_a_shared_formal() {
    let test = fixture();
    let map = test
        .compile()
        .expect("multipass compile should succeed");
    let serve_rs = map.get("serve.rs").expect("serve.rs");
    let feed_rs = map.get("feed.rs").expect("feed.rs");

    eprintln!("serve.rs:\n{serve_rs}\nfeed.rs:\n{feed_rs}");

    // `ServeState` is Copy and stays by value (OWN-COPY-SEED); `startup` is only read, so it is shared (OWN-READONLY)
    // and the call lends the list it is given.
    assert!(
        serve_rs.contains("fn on_startup(state: ServeState, startup: &Vec<i64>)"),
        "state by value, startup shared. Got:\n{serve_rs}"
    );
    assert!(
        feed_rs.contains("on_startup(state.clone(), &encode_startup("),
        "the call must match both formals. Got:\n{feed_rs}"
    );
    test.assert_compiles_without_error();
}
