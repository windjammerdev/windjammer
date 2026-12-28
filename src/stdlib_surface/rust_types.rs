//! The Rust types `std/rust_core.wji` declares: the full path of each and whether a value of it is `Copy`, read from the
//! `@rustc(path = "..", copy = "..")` decorator on its trait. A reader of generated Rust (`ir::explain`) looks the path
//! of a type up here, after the file's own declarations and imports said what the name means; the name alone decides
//! nothing.

use super::lowering::RawDecorator;

/// When a value of a declared type is `Copy`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Copying {
    Always,
    Never,
    /// When its type arguments are (`Option<T>`).
    Arguments,
}

impl Copying {
    pub const ALL: [Copying; 3] = [Copying::Always, Copying::Never, Copying::Arguments];

    /// The word `copy = ".."` spells.
    pub fn word(self) -> &'static str {
        match self {
            Copying::Always => "always",
            Copying::Never => "never",
            Copying::Arguments => "arguments",
        }
    }
}

/// One declared Rust type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RustType {
    /// The trait of `std/rust_core.wji` that declares it.
    pub declared_by: String,
    /// Its full path (`std::collections::HashMap`).
    pub path: String,
    /// In scope in every Rust file without a `use`.
    pub in_prelude: bool,
    pub copying: Copying,
    /// The type a value of it is lent as (`str` for `String`): the same methods, never held by value.
    pub lent_as: Option<String>,
}

/// Every declared Rust type, by path and, for the ones Rust knows without a `use`, by name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RustTypes {
    types: Vec<RustType>,
}

impl RustTypes {
    /// The table of `traits` (each with its own decorators). A malformed decorator is an error, never a dropped type.
    pub fn from_declarations<'a>(
        traits: impl IntoIterator<Item = (&'a str, Vec<RawDecorator>)>,
    ) -> Result<RustTypes, String> {
        let mut types = Vec::new();
        for (name, decorators) in traits {
            for d in decorators.iter().filter(|d| d.name == TYPE_DECORATOR) {
                types.push(
                    read(name, d)
                        .map_err(|e| format!("trait `{name}`: `@{TYPE_DECORATOR}` {e}"))?,
                );
            }
        }
        Ok(RustTypes { types })
    }

    /// The declared type at a full path.
    pub fn at_path(&self, path: &str) -> Option<&RustType> {
        self.types.iter().find(|t| t.path == path)
    }

    /// The declared type Rust's prelude gives this name.
    pub fn in_prelude(&self, name: &str) -> Option<&RustType> {
        self.types
            .iter()
            .find(|t| t.in_prelude && t.path.rsplit("::").next() == Some(name))
    }

    /// The declared type whose values are lent as the primitive `name`.
    pub fn lent_as(&self, name: &str) -> Option<&RustType> {
        self.types
            .iter()
            .find(|t| t.lent_as.as_deref() == Some(name))
    }

    /// The type a trait of the surface declares.
    pub fn declared_by(&self, trait_name: &str) -> Option<&RustType> {
        self.types.iter().find(|t| t.declared_by == trait_name)
    }

    /// Whether `path` lies in a crate the surface declares types of (Rust's library, the runtime).
    pub fn declares_crate_of(&self, path: &str) -> bool {
        let crate_of = |p: &str| p.split("::").next().map(str::to_string);
        self.types
            .iter()
            .any(|t| crate_of(&t.path) == crate_of(path))
    }

    pub fn iter(&self) -> impl Iterator<Item = &RustType> {
        self.types.iter()
    }
}

/// The decorator that says which Rust type a trait declares.
pub(super) const TYPE_DECORATOR: &str = "rustc";

fn read(trait_name: &str, d: &RawDecorator) -> Result<RustType, String> {
    if let Some((k, _)) = d
        .args
        .iter()
        .find(|(k, _)| !["path", "prelude", "copy", "lent_as"].contains(&k.as_str()))
    {
        return Err(format!("has no argument `{k}`"));
    }
    let path = d.arg("path").ok_or("needs `path = \"..\"`")?;
    let word = d.arg("copy").ok_or("needs `copy = \"..\"`")?;
    let copying = Copying::ALL
        .into_iter()
        .find(|c| c.word() == word)
        .ok_or_else(|| format!("`copy = \"{word}\"`: one of `always`, `never`, `arguments`"))?;
    let in_prelude = match d.arg("prelude") {
        None => false,
        Some("yes") => true,
        Some(other) => return Err(format!("`prelude = \"{other}\"`: only `yes`")),
    };
    Ok(RustType {
        declared_by: trait_name.to_string(),
        path: path.to_string(),
        in_prelude,
        copying,
        lent_as: d.arg("lent_as").map(str::to_string),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dec(args: &[(&str, &str)]) -> Vec<RawDecorator> {
        vec![RawDecorator {
            name: TYPE_DECORATOR.into(),
            args: args
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
        }]
    }

    #[test]
    fn a_type_is_found_by_its_path_and_only_a_prelude_type_by_its_name() {
        let t = RustTypes::from_declarations([
            ("Bag", dec(&[("path", "std::bags::Bag"), ("copy", "never")])),
            (
                "Text",
                dec(&[
                    ("path", "std::text::Text"),
                    ("prelude", "yes"),
                    ("copy", "never"),
                    ("lent_as", "txt"),
                ]),
            ),
        ])
        .unwrap();
        assert_eq!(t.at_path("std::bags::Bag").unwrap().copying, Copying::Never);
        assert!(t.at_path("Bag").is_none() && t.in_prelude("Bag").is_none());
        assert_eq!(t.in_prelude("Text").unwrap().path, "std::text::Text");
        assert_eq!(t.lent_as("txt").unwrap().declared_by, "Text");
    }

    #[test]
    fn a_malformed_declaration_is_an_error() {
        for (args, want) in [
            (vec![("copy", "never")], "needs `path"),
            (vec![("path", "a::B")], "needs `copy"),
            (
                vec![("path", "a::B"), ("copy", "sometimes")],
                "one of `always`",
            ),
            (
                vec![("path", "a::B"), ("copy", "never"), ("prelude", "no")],
                "only `yes`",
            ),
            (
                vec![("path", "a::B"), ("copy", "never"), ("on", "u64")],
                "no argument `on`",
            ),
        ] {
            let e = RustTypes::from_declarations([("B", dec(&args))]).unwrap_err();
            assert!(e.contains(want), "{e}");
        }
    }
}
