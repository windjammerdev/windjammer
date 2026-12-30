use super::*;
use crate::parser::Program;
use crate::resolve::{collect_scopes, PackageTraitNames};
use std::path::PathBuf;

fn parsed(src: &str) -> Program<'static> {
    let tokens = crate::lexer::Lexer::new(src).tokenize_with_locations();
    crate::parser::Parser::new(tokens).parse().expect("parse")
}

/// The type names of the files `(module, source)` of one package, in the same order.
fn package(sources: &[(&str, &str)]) -> Vec<TypeNames> {
    let programs: Vec<_> = sources.iter().map(|(_, src)| parsed(src)).collect();
    let files: Vec<ParsedFile<'_>> = sources
        .iter()
        .zip(&programs)
        .map(|((module, _), program)| {
            let path: Vec<String> = module
                .split("::")
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect();
            ParsedFile::new(path, PathBuf::from(format!("{module}.wj")), program)
        })
        .collect();
    let taken = programs
        .iter()
        .flat_map(|p| declared_names(&p.items))
        .collect();
    let scopes = std::cell::OnceCell::new();
    files
        .iter()
        .map(|f| of_file(f, &taken, || scopes.get_or_init(|| collect_scopes(&files))))
        .collect()
}

fn alone(src: &str) -> TypeNames {
    package(&[("", src)]).remove(0)
}

const OWN: &str = "pub struct Map<K, V> { keys: Vec<K>, values: Vec<V> }\n";

#[test]
fn a_name_nobody_declares_is_stds_and_a_path_is_what_it_leads_to() {
    let names = alone("use std::map\nfn main() {}\n");
    for written in [
        "Map",
        "Map<string, int>",
        "map::Map",
        "map.Map",
        "std::map::Map",
    ] {
        assert_eq!(
            names.std_type(&[], written),
            Some(StdType::Map),
            "{written}"
        );
    }
    for written in ["Table", "app::Map", "map::HashMap", "Signal", "string"] {
        assert_eq!(names.std_type(&[], written), None, "{written}");
    }
}

#[test]
fn a_declared_type_is_the_programs_but_the_std_path_is_not() {
    let names = alone(OWN);
    assert_eq!(names.std_type(&[], "Map<string, int>"), None);
    assert_eq!(names.std_type(&[], "std::map::Map"), Some(StdType::Map));
    assert_eq!(names.std_type(&[], "OrderedMap"), Some(StdType::OrderedMap));
    for declared in [
        "enum Box { A }",
        "type Box = int",
        "trait Box { fn f(self) }",
    ] {
        assert_eq!(alone(declared).std_type(&[], "Box"), None, "{declared}");
    }
}

/// One module declares `Map`, one imports that, one imports std's, one renames another type to `Map`.
#[test]
fn each_module_says_what_it_means() {
    let names = package(&[
        ("shapes", OWN),
        ("own", "use crate::shapes::Map\n"),
        ("glob", "use crate::shapes::*\n"),
        ("stds", "use std::map::Map\n"),
        ("std_glob", "use std::map::*\n"),
        ("other", "use dep::tables::Map\n"),
        ("renamed", "use dep::tables::Table as Map\n"),
    ]);
    let means = |i: usize| names[i].std_type(&[], "Map");
    assert_eq!([means(0), means(1), means(2)], [None, None, None]);
    assert_eq!(
        [means(3), means(4)],
        [Some(StdType::Map), Some(StdType::Map)]
    );
    assert_eq!([means(5), means(6)], [None, None]);
    let by_name: Vec<bool> = names.iter().map(|n| n.imports(&[], StdType::Map)).collect();
    assert_eq!(by_name, [false, false, false, true, false, false, false]);
    // where the name is not the declared one's, an inferred type of that name can be either
    let unsure: Vec<bool> = names
        .iter()
        .map(|n| n.is_declared_elsewhere(&[], "Map"))
        .collect();
    assert_eq!(unsure, [false, false, false, true, true, true, true]);
}

/// What a glob of another package brings in is not known; std says what its modules have, whatever stands beside it.
#[test]
fn a_glob_of_std_brings_in_what_std_declares() {
    let names = package(&[
        ("shapes", OWN),
        ("std_first", "use std::map::*\nuse dep::*\n"),
        ("std_last", "use dep::*\nuse std::map::*\n"),
        ("named", "use dep::Map\nuse std::map::*\n"),
        ("dep_only", "use dep::*\n"),
    ]);
    let means: Vec<_> = names[1..].iter().map(|n| n.std_type(&[], "Map")).collect();
    assert_eq!(means, [Some(StdType::Map), Some(StdType::Map), None, None]);
    // always in scope, so a glob of another package does not take it
    assert_eq!(names[4].std_type(&[], "Box"), Some(StdType::Box));
}

#[test]
fn an_inline_module_has_a_scope_of_its_own() {
    let names = alone(&format!(
        "{OWN}mod inner {{\n    use std::map::Map\n}}\nmod blank {{\n    fn f() {{}}\n}}\n"
    ));
    let at = |module: &str| names.std_type(&[module.to_string()], "Map");
    assert_eq!(names.std_type(&[], "Map"), None);
    assert_eq!(at("inner"), Some(StdType::Map));
    assert!(
        names.imports(&["inner".to_string()], StdType::Map) && !names.imports(&[], StdType::Map)
    );
    assert_eq!(
        at("blank"),
        None,
        "neither the file's own `Map` nor std's is in scope there"
    );
}

/// A build has the modules of std that it imports among its files; the `Map` that `std/map.wj` declares is still std's.
#[test]
fn what_a_file_of_std_declares_is_stds() {
    let of = |file: &str, src: &str| {
        let tokens = crate::lexer::Lexer::new(src).tokenize_with_locations();
        let mut parser =
            crate::parser::Parser::new_with_source(tokens, file.to_string(), src.to_string());
        (PathBuf::from(file), parser.parse().expect("parse"))
    };
    let main = of("main.wj", "use crate::stats::tally\nfn main() {}\n");
    for (dir, stds) in [("std", true), ("src", false)] {
        let map = of(&format!("{dir}/map.wj"), OWN);
        let files = [
            ParsedFile::new(vec!["map".to_string()], map.0.clone(), &map.1),
            ParsedFile::new(Vec::new(), main.0.clone(), &main.1),
        ];
        let names = PackageTraitNames::beside_std(&files, |file| file.starts_with("std"));
        let names = names.of(&main.1);
        assert_eq!(names.types().std_type(&[], "Map").is_some(), stds);
        assert_eq!(names.types().is_declared_elsewhere(&[], "Map"), !stds);
    }
}
