use super::*;

fn parsed(file: &str, src: &str) -> Program<'static> {
    let tokens = crate::lexer::Lexer::new(src).tokenize_with_locations();
    crate::parser::Parser::new_with_source(tokens, file.to_string(), src.to_string())
        .parse()
        .expect("parse")
}

/// The names of the files `(module path, source)` of one package, in the same order.
fn package(sources: &[(&str, &str)]) -> Vec<Arc<TraitNames>> {
    let named: Vec<(Vec<String>, PathBuf, Program<'static>)> = sources
        .iter()
        .map(|(module, src)| {
            let path: Vec<String> = module
                .split("::")
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect();
            let file = format!("{}.wj", if module.is_empty() { "main" } else { module });
            let program = parsed(&file, src);
            (path, PathBuf::from(file), program)
        })
        .collect();
    let files: Vec<ParsedFile<'_>> = named
        .iter()
        .map(|(m, f, p)| ParsedFile::new(m.clone(), f.clone(), p))
        .collect();
    let names = PackageTraitNames::new(&files);
    named.iter().map(|(_, _, p)| names.of(p)).collect()
}

fn alone(src: &str) -> Arc<TraitNames> {
    package(&[("", src)]).remove(0)
}

const IMPL: &str = "struct P { n: int }\nimpl Display for P { fn show(self) -> int { self.n } }\n";

#[test]
fn a_name_nobody_declares_is_stds() {
    let names = alone(IMPL);
    assert_eq!(names.builtin(&[], "Display"), Some(DerivableTrait::Display));
    assert_eq!(
        names.builtin(&[], "std::fmt::Display"),
        Some(DerivableTrait::Display)
    );
    assert_eq!(
        names.builtin(&[], "Into<string>"),
        Some(DerivableTrait::Into)
    );
    assert_eq!(names.builtin(&[], "Shape"), None);
    assert_eq!(names.builtin(&[], "other::fmt::Display"), None);
    assert!(!names.is_taken(DerivableTrait::Display));
}

#[test]
fn a_declared_trait_is_the_programs() {
    let names = alone(&format!(
        "trait Display {{ fn show(&self) -> int }}\n{IMPL}"
    ));
    assert_eq!(names.builtin(&[], "Display"), None);
    assert!(names.is_taken(DerivableTrait::Display));
    assert!(!names.is_taken(DerivableTrait::Debug));
}

#[test]
fn a_type_of_that_name_takes_it_too() {
    let names = alone("struct Read { n: int }\nfn f<T: Write>(x: T) -> int { 1 }\n");
    assert!(names.is_taken(DerivableTrait::Read));
    assert_eq!(names.builtin(&[], "Write"), Some(DerivableTrait::Write));
}

#[test]
fn an_import_decides_what_a_name_means() {
    let renamed = alone("use std::fmt::Display as Show\nstruct P { n: int }\nimpl Show for P { fn fmt(self) -> int { 1 } }\n");
    assert_eq!(renamed.builtin(&[], "Show"), Some(DerivableTrait::Display));

    let shapes = "pub trait Display { fn show(&self) -> int }\n";
    let own = format!("use shapes::Display\n{IMPL}");
    let glob = format!("use shapes::*\n{IMPL}");
    let std = format!("use std::fmt::Display\n{IMPL}");
    let names = package(&[
        ("", "fn main() {}\n"),
        ("shapes", shapes),
        ("a", &own),
        ("b", &glob),
        ("c", &std),
        ("d", IMPL),
    ]);
    let meant: Vec<_> = names[2..]
        .iter()
        .map(|n| n.builtin(&[], "Display"))
        .collect();
    assert_eq!(
        meant,
        [
            None,
            None,
            Some(DerivableTrait::Display),
            Some(DerivableTrait::Display)
        ]
    );
}

/// Where the package has a trait of that name, std's is written by its path in generated code, else as it stands.
#[test]
fn stds_trait_is_spelled_by_path_beside_an_own_one() {
    let shapes =
        "pub trait Write { fn put(&self) -> int }\npub trait Display { fn show(&self) -> int }\n";
    let user = "use std::io::Write\nfn f<T: Write + Debug + Display>(x: T) -> int { 1 }\n";
    let names = package(&[("", "fn main() {}\n"), ("shapes", shapes), ("user", user)]);
    assert_eq!(
        names[2].path_beside_own(&[], "Write"),
        Some("std::io::Write")
    );
    assert_eq!(
        names[2].path_beside_own(&[], "Display"),
        Some("std::fmt::Display")
    );
    assert_eq!(names[2].path_beside_own(&[], "Debug"), None);
    assert_eq!(names[1].path_beside_own(&[], "Write"), None);
}

#[test]
fn an_inline_module_has_a_scope_of_its_own() {
    let src = format!("mod inner {{\n    pub trait Display {{ fn show(&self) -> int }}\n    {IMPL}\n}}\nstruct Q {{ n: int }}\nimpl Display for Q {{ fn fmt(self) -> int {{ 1 }} }}\n");
    let names = alone(&src);
    assert_eq!(names.builtin(&["inner".to_string()], "Display"), None);
    assert_eq!(names.builtin(&[], "Display"), Some(DerivableTrait::Display));
    assert_eq!(
        names.path_beside_own(&[], "Display"),
        Some("std::fmt::Display")
    );
}

/// A trait of another package is not std's, whatever it is called; one of serde is the one serde declares.
#[test]
fn another_packages_trait_is_not_a_built_in_one() {
    let names = alone("use shapes_kit::Display\nuse serde::Serialize\nstruct P { n: int }\nimpl Display for P { fn show(self) -> int { 1 } }\nfn f<T: Serialize>(x: T) -> int { 1 }\n");
    assert_eq!(names.builtin(&[], "Display"), None);
    assert_eq!(
        names.builtin(&[], "Serialize"),
        Some(DerivableTrait::Serialize)
    );
}

#[test]
fn the_traits_a_module_imports_under_their_own_names() {
    let p = parsed("main.wj", "use std::fmt::Display\nuse std::ops::Add as Plus\nuse std::cmp::{Ord, PartialOrd}\nuse shapes::Hash\n");
    let imported: Vec<_> = imported_builtin_traits(&p.items).into_iter().collect();
    assert_eq!(
        imported,
        [
            DerivableTrait::Display,
            DerivableTrait::PartialOrd,
            DerivableTrait::Ord
        ]
    );
}
