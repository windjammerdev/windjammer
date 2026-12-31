use super::*;

fn parsed(src: &str) -> Program<'static> {
    let tokens = crate::lexer::Lexer::new(src).tokenize_with_locations();
    crate::parser::Parser::new(tokens).parse().expect("parse")
}

/// Is `word` spelled anywhere in the items of `program`, apart from the imports as written?
fn spells(program: &Program<'static>, word: &str) -> bool {
    let items: Vec<_> = program
        .items
        .iter()
        .filter(|i| !matches!(i, Item::Use { .. }))
        .collect();
    format!("{items:?}").contains(&format!("\"{word}\""))
}

fn imports(program: &Program<'static>) -> Vec<String> {
    let path = |i: &Item<'static>| match i {
        Item::Use {
            path, alias: None, ..
        } => Some(path.join("::")),
        _ => None,
    };
    program.items.iter().filter_map(path).collect()
}

#[test]
fn a_function_is_spelled_through_its_module() {
    let p = by_std_path(parsed(
        "use std::math::sqrt as root\nfn main() { root(4.0) }",
    ));
    assert!(spells(&p, "math::sqrt") && !spells(&p, "root"));
    assert_eq!(imports(&p), ["std::math"]);
}

#[test]
fn a_type_is_spelled_by_its_name() {
    let p = by_std_path(parsed(
        "use std::map::Map as Dict\nfn f(d: Dict<string, int>) -> int { Dict::new().len() }",
    ));
    assert!(spells(&p, "Map") && spells(&p, "Map::new"), "{:?}", p.items);
    assert_eq!(imports(&p), ["std::map::Map"]);
}

#[test]
fn a_word_the_program_uses_for_something_else_leaves_the_full_path() {
    for own in [
        "struct Map { n: int }",
        "use shapes::Map",
        "fn g<Map>(m: Map) {}",
        "use std::other::Map",
    ] {
        let p = by_std_path(parsed(&format!(
            "use std::map::Map as Dict\n{own}\nfn f(d: Dict<string, int>) {{}}"
        )));
        assert!(spells(&p, "std::map::Map"), "{own}: {:?}", p.items);
        assert!(!imports(&p).contains(&"std::map::Map".to_string()), "{own}");
    }
    // `Result<T>` is the language's own type, not `std::io::Result`
    let p = by_std_path(parsed(
        "use std::io::Result as Outcome\nfn f(r: Outcome) {}",
    ));
    assert!(spells(&p, "std::io::Result"));
}

#[test]
fn what_hides_the_new_name_keeps_it() {
    for body in [
        "let root = 2.0\n    root",
        "for root in xs { println(root) }",
        "let f = |root| root + 1.0\n    f(1.0)",
    ] {
        let p = by_std_path(parsed(&format!(
            "use std::math::sqrt as root\nfn main() {{\n    {body}\n}}"
        )));
        assert!(spells(&p, "root") && !spells(&p, "math::sqrt"), "{body}");
    }
    let p = by_std_path(parsed(
        "use std::log::LogLevel as Level\nfn f<Level>(l: Level) {}",
    ));
    assert!(spells(&p, "Level") && !spells(&p, "LogLevel"));
}

#[test]
fn a_block_import_holds_in_its_block_only() {
    let p = by_std_path(parsed("fn f() {\n    if true {\n        use std::math::sqrt as root\n        root(1.0)\n    }\n    root(2.0)\n}"));
    assert!(spells(&p, "math::sqrt") && spells(&p, "root"));
}

#[test]
fn other_imports_are_left_alone() {
    for src in [
        "use std::math::sqrt\nfn main() { sqrt(1.0) }",
        "use shapes::area as root\nfn main() { root(1.0) }",
        "use std::math as math\nfn main() { math::sqrt(1.0) }",
    ] {
        assert!(with_renames_resolved(&parsed(src)).is_none(), "{src}");
    }
}

fn with_reexport(from: &str, src: &str) -> Option<Program<'static>> {
    let (text, main) = (parsed(from), parsed(src));
    let module = ["text".to_string()];
    let files = [
        ModuleFile {
            package: &[],
            module: &module,
            program: &text,
        },
        ModuleFile {
            package: &[],
            module: &[],
            program: &main,
        },
    ];
    with_std_names_resolved(files[1], &StdReexports::of(files.iter().copied()))
}

#[test]
fn a_name_that_a_module_passes_on_is_the_std_item() {
    for from in [
        "pub use std::math::sqrt as root",
        "use std::math::sqrt\npub use std::math::sqrt as root",
    ] {
        for import in [
            "use crate::text::root",
            "use text::root",
            "use text::{root}",
            "use text::*",
        ] {
            let p =
                with_reexport(from, &format!("{import}\nfn main() {{ root(1.0) }}")).expect(import);
            assert!(spells(&p, "math::sqrt"), "{import}: {:?}", p.items);
        }
    }
    let own_wins = "use text::*\nfn root(x: float) -> float { x }\nfn main() { root(1.0) }";
    assert!(with_reexport("pub use std::math::sqrt as root", own_wins)
        .is_none_or(|p| !spells(&p, "math::sqrt")));
    assert!(
        with_reexport(
            "use std::math::sqrt as root",
            "use text::root\nfn main() { root(1.0) }"
        )
        .is_none(),
        "a private import is not passed on"
    );
}
