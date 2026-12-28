#![cfg(any(
    not(any(
        feature = "parser_tests",
        feature = "analyzer_tests",
        feature = "codegen_tests",
        feature = "interpreter_tests",
        feature = "conformance_tests",
        feature = "integration_tests",
    )),
    feature = "parser_tests",
))]

//! A `use` item's location is its `use` keyword, whether it is a top-level item, a `pub use`
//! or a statement in a body, and however many lines its path spans. A diagnostic about the
//! import points at the line it starts on.

use windjammer::lexer::Lexer;
use windjammer::parser::ast::*;
use windjammer::parser_impl::Parser;

fn line_col(loc: &SourceLocation) -> (usize, usize) {
    let l = loc.as_ref().expect("a use item has a location");
    (l.line, l.column)
}

fn use_locations(src: &str) -> Vec<(usize, usize)> {
    let mut lexer = Lexer::new(src);
    let parser = Box::leak(Box::new(Parser::new(lexer.tokenize_with_locations())));
    let program: &'static Program<'static> = Box::leak(Box::new(parser.parse().expect("parses")));
    let mut out = Vec::new();
    for item in &program.items {
        match item {
            Item::Use { location, .. } => out.push(line_col(location)),
            Item::Function { decl, .. } => {
                for stmt in &decl.body {
                    if let Statement::Use { location, .. } = stmt {
                        out.push(line_col(location));
                    }
                }
            }
            _ => {}
        }
    }
    out
}

#[test]
fn a_top_level_use_is_located_at_its_keyword() {
    assert_eq!(use_locations("use std::collections::HashMap\nfn main() {}\n"), vec![(1, 1)]);
}

#[test]
fn a_use_whose_path_spans_lines_is_located_where_it_starts() {
    let src = "use std::collections::{\n    HashMap,\n    HashSet,\n}\n\nfn main() {}\n";
    assert_eq!(use_locations(src), vec![(1, 1)]);
}

#[test]
fn a_pub_use_is_located_at_its_use_keyword() {
    let src = "pub use std::collections::{\n    HashMap,\n}\nfn main() {}\n";
    assert_eq!(use_locations(src), vec![(1, 5)]);
}

#[test]
fn a_use_in_a_body_is_located_at_its_keyword() {
    let src = "fn main() {\n    use std::collections::{\n        HashMap,\n    }\n    let n = 1\n}\n";
    assert_eq!(use_locations(src), vec![(2, 5)]);
}
