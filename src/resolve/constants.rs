//! Which `const` a bare name written as a pattern denotes. In Rust and in Windjammer a pattern that names a constant in
//! scope compares with its value; the declaration decides, never the spelling of the name.

use super::def::{DefId, DefKind};
use super::lookup::{Found, Ns};
use super::lookup_walk::Lookups;
use super::uses::Binding;
use crate::parser::Type;

/// A constant a bare name denotes in some module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NamedConstant {
    /// Declared in the program; the name of the enum its declared type is, if it is one.
    Declared { enum_name: Option<String> },
    /// The name comes from outside of the program (a crate, std, a module that was not given): the path it stands for,
    /// and whether a `use` names it (`use dep::m::LIMIT`) or only a glob could bring it in (`use dep::m::*`).
    Outside { path: Vec<String>, by_name: bool },
}

impl Lookups<'_, '_> {
    /// The constant `name` denotes as a value in `module`: one the module declares or imports (by name, under an alias, or
    /// through a glob or a re-export). `None` when the name denotes something else in the program, or nothing.
    pub fn constant_named(&self, module: DefId, name: &str) -> Option<NamedConstant> {
        let found = self.lookup(module, name, Ns::Value);
        let declared = found.iter().find_map(|f| match f {
            Found::Def(d) if self.defs.get(*d).kind == DefKind::Const => Some(*d),
            _ => None,
        });
        if let Some(def) = declared {
            return Some(NamedConstant::Declared {
                enum_name: self.const_enum_name(def),
            });
        }
        found.into_iter().find_map(|f| match f {
            Found::External(path) => Some(NamedConstant::Outside {
                path,
                by_name: self.imports_by_name(module, name),
            }),
            Found::Def(_) => None,
        })
    }

    pub(super) fn imports_by_name(&self, module: DefId, name: &str) -> bool {
        self.modules[&module]
            .uses
            .iter()
            .any(|u| matches!(&u.binding, Binding::Named(n) if n == name))
    }

    /// The enum the declared type of `constant` names, through type aliases.
    fn const_enum_name(&self, constant: DefId) -> Option<String> {
        let Some(Type::Custom(written)) = self.const_types.get(&constant) else {
            return None;
        };
        let segments: Vec<String> = written.split("::").map(str::to_string).collect();
        self.resolve_type_path(self.defs.get(constant).module, &segments)
            .into_iter()
            .find_map(|f| match f {
                Found::Def(d) => {
                    let def = self.defs.get(self.follow_alias(d)?);
                    (def.kind == DefKind::Enum).then(|| def.name.clone())
                }
                // the enum is declared outside of the program: known by its name alone
                Found::External(path) => path.last().cloned(),
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resolve::{collect_scopes, Lookups, ParsedFile};

    /// What `name` denotes in `module` of a program of `(module, text)`.
    fn named(files: &[(&str, &str)], module: &str, name: &str) -> Option<NamedConstant> {
        let programs: Vec<_> = files
            .iter()
            .map(|(m, text)| {
                let mut lexer = crate::lexer::Lexer::new(text);
                let parser = Box::leak(Box::new(crate::parser::Parser::new(
                    lexer.tokenize_with_locations(),
                )));
                (*m, parser.parse().expect("parse"))
            })
            .collect();
        let path = |m: &str| -> Vec<String> {
            m.split("::")
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect()
        };
        let inputs: Vec<ParsedFile<'_>> = programs
            .iter()
            .map(|(m, p)| ParsedFile::new(path(m), std::path::PathBuf::from(format!("{m}.wj")), p))
            .collect();
        let scopes = collect_scopes(&inputs);
        let lookups = Lookups::new(&scopes);
        lookups.constant_named(scopes.module_at(&path(module)).expect("module"), name)
    }

    fn plain() -> Option<NamedConstant> {
        Some(NamedConstant::Declared { enum_name: None })
    }

    const LIMITS: (&str, &str) = (
        "limits",
        "pub const EMPTY: int = 0\npub const Top: int = 7\n",
    );

    #[test]
    fn a_constant_is_found_where_it_is_declared_or_imported_and_nowhere_else() {
        let own = ("own", "const EMPTY: int = 0\nenum Slot { EMPTY }\n");
        let by_name = ("by_name", "use crate::limits::EMPTY\n");
        let alias = ("alias", "use crate::limits::Top as Full\n");
        let glob = ("glob", "use crate::limits::*\n");
        let other = ("other", "enum Slot { EMPTY, Full }\n");
        let files = [LIMITS, own, by_name, alias, glob, other];
        assert_eq!(named(&files, "own", "EMPTY"), plain());
        assert_eq!(named(&files, "by_name", "EMPTY"), plain());
        assert_eq!(named(&files, "alias", "Full"), plain());
        assert_eq!(
            named(&files, "alias", "Top"),
            None,
            "the alias is the only name it has there"
        );
        assert_eq!(named(&files, "glob", "Top"), plain());
        assert_eq!(
            named(&files, "other", "EMPTY"),
            None,
            "a constant of a module that is not imported"
        );
    }

    #[test]
    fn an_imported_variant_is_not_a_constant() {
        let slot = ("slot", "pub enum Slot { EMPTY }\n");
        let user = (
            "user",
            "use crate::slot::Slot::EMPTY\nuse crate::limits::*\n",
        );
        assert_eq!(named(&[LIMITS, slot, user], "user", "EMPTY"), None);
    }

    #[test]
    fn the_enum_a_constant_holds_is_known_through_an_alias() {
        let text = "enum Slot { Start }\ntype Place = Slot\nconst Start: Place = Slot::Start\n";
        assert_eq!(
            named(&[("", text)], "", "Start"),
            Some(NamedConstant::Declared {
                enum_name: Some("Slot".into())
            })
        );
    }

    #[test]
    fn a_name_from_outside_says_how_it_was_imported() {
        let by_name = named(&[("", "use dep::limits::EMPTY\n")], "", "EMPTY");
        let path = vec!["dep".to_string(), "limits".to_string(), "EMPTY".to_string()];
        assert_eq!(
            by_name,
            Some(NamedConstant::Outside {
                path,
                by_name: true
            })
        );
        let by_glob = named(&[("", "use dep::limits::*\n")], "", "EMPTY");
        let Some(NamedConstant::Outside { path, by_name }) = by_glob else {
            panic!("a glob from outside can bring in any name: {by_glob:?}");
        };
        assert!(!by_name);
        assert_eq!(path.first().map(String::as_str), Some("dep"));
        assert_eq!(path.last().map(String::as_str), Some("EMPTY"));
    }
}
