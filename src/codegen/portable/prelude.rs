//! Windjammer-source preludes for the portable (Go/JS/TS) backends.
//!
//! `std::arena` (ADR-0025) is implemented for these targets in Windjammer itself (`prelude/arena.wj`): a program that
//! imports it gets the prelude's items prepended and the import dropped, then both emitters lower it like user code.

use crate::parser::{Item, Parser, Program};
use crate::resolve::expand_use;

/// A std module written in Windjammer for these targets, by the module path it implements.
struct Prelude {
    module: &'static [&'static str],
    file: &'static str,
    source: &'static str,
}

const ARENA: Prelude = Prelude {
    module: &["std", "arena"],
    file: "std/arena.wj",
    source: include_str!("prelude/arena.wj"),
};

/// The program with the `std::arena` prelude merged in, or `None` when it does not import `std::arena`.
pub fn with_arena_prelude<'a>(program: &Program<'a>) -> Option<Program<'a>> {
    if !crate::analyzer::arena_escape::uses_arenas(program) {
        return None;
    }
    let tokens = crate::lexer::Lexer::new(ARENA.source).tokenize_with_locations();
    let prelude: Program<'static> =
        Parser::new_with_source(tokens, ARENA.file.into(), ARENA.source.into())
            .parse()
            .expect("arena prelude parses");
    let mut items: Vec<Item<'a>> = prelude.items.clone();
    items.extend(
        program
            .items
            .iter()
            .filter(|i| !ARENA.is_imported_by(i))
            .cloned(),
    );
    Some(Program::from_items_of(items, [program, &prelude]))
}

impl Prelude {
    /// Whether `item` is an import of this module or of something in it.
    fn is_imported_by(&self, item: &Item) -> bool {
        let Item::Use {
            path,
            alias,
            is_pub,
            location,
        } = item
        else {
            return false;
        };
        let within = |used: &[String]| {
            used.len() >= self.module.len()
                && used
                    .iter()
                    .zip(self.module)
                    .all(|(segment, name)| segment == name)
        };
        expand_use(path, alias, *is_pub, location)
            .iter()
            .all(|decl| within(&decl.segments))
    }
}
