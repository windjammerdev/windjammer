#![cfg(any(
    not(any(
        feature = "parser_tests",
        feature = "codegen_tests",
        feature = "codegen_tests",
        feature = "interpreter_tests",
        feature = "conformance_tests",
        feature = "integration_tests",
    )),
    feature = "codegen_tests",
))]

//! A `&mut place` written in the source is the place the callee writes. Call-site coercion never
//! strips it, whatever ownership the callee's signature records: `Vec::push(&mut rows[1], 9)`
//! passed as `rows[1].clone()` would push onto a copy and lose the write.

#[path = "common/test_utils.rs"]
mod test_utils;

fn main_of(src: &str) -> String {
    let generated = test_utils::compile_single(src);
    let start = generated.find("fn main()").expect("emitted main");
    generated[start..].to_string()
}

#[test]
fn a_type_path_call_keeps_the_source_mut_borrow_of_an_element() {
    let main = main_of(
        r#"
fn main() {
    let mut rows: Vec<Vec<int>> = [[1], [2]]
    Vec::push(&mut rows[1], 9)
    println("${rows[1].len()}")
}
"#,
    );
    assert!(main.contains("Vec::push(&mut rows[1], 9"), "the `&mut` of the source is kept:\n{main}");
    assert!(!main.contains("rows[1].clone()"), "the element is not copied:\n{main}");
}

#[test]
fn a_type_path_call_keeps_the_source_mut_borrow_of_a_field() {
    let main = main_of(
        r#"
struct P {
    name: string,
}

fn main() {
    let mut p = P { name: "a" }
    String::push_str(&mut p.name, "x")
    println(p.name)
}
"#,
    );
    assert!(main.contains("String::push_str(&mut p.name,"), "the `&mut` of the source is kept:\n{main}");
    assert!(!main.contains("p.name.clone()"), "the field is not copied:\n{main}");
}
