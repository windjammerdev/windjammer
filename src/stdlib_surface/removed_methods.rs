//! The std methods ADR-0039 removed and what to write instead, read from `docs/std_surface.toml`: the `methods` of a
//! `removed` row name each method, the surface type it was on (a trait of `std/rust_core.wji`) and its replacement. No
//! engine provides a method listed there and no declaration names it (tests/removed_methods_test.rs), so the front end
//! refuses it on every target (WJ0015) and quotes the row.

const SURFACE: &str = include_str!("../../docs/std_surface.toml");

/// One removed method of one surface type.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct RemovedMethod {
    /// The surface type (trait of `std/rust_core.wji`) that had it: `String`, `Option`, `Iterator`, ...
    pub on: String,
    pub name: String,
    /// What to write instead, for the reader.
    pub say: String,
    /// The text that replaces `.name(args)` in a call, `{0}` and `{1}` being its arguments (`{0}` alone: all it was
    /// given, a closure with two parameters too): a fix that keeps the program's meaning. Absent where the rewrite needs a decision or more than the call's own text.
    pub write: Option<String>,
}

#[derive(serde::Deserialize)]
struct Row {
    #[serde(default)]
    methods: Vec<RemovedMethod>,
}

#[derive(serde::Deserialize)]
struct Removed {
    removed: Vec<Row>,
}

/// Every removed method. Reading them parses the `removed` list of docs/std_surface.toml, so whoever asks more than once
/// keeps the value (`check::local_mut::facts`), and a program that calls only declared methods never asks.
#[derive(Debug)]
pub struct RemovedMethods {
    rows: Vec<RemovedMethod>,
}

impl RemovedMethods {
    pub fn load() -> Self {
        Self::parse(SURFACE)
    }

    /// The canonical rows above the `removed` list are not read.
    fn parse(surface: &str) -> Self {
        let at = surface
            .find("\nremoved = [")
            .expect("docs/std_surface.toml has a `removed` list");
        let list: Removed = toml::from_str(&surface[at..])
            .unwrap_or_else(|e| panic!("docs/std_surface.toml, `removed`: {e}"));
        Self {
            rows: list.removed.into_iter().flat_map(|r| r.methods).collect(),
        }
    }

    pub fn all(&self) -> &[RemovedMethod] {
        &self.rows
    }

    /// The row of the removed method `name` of surface type `on`.
    pub fn on_type(&self, on: &str, name: &str) -> Option<&RemovedMethod> {
        self.rows.iter().find(|m| m.on == on && m.name == name)
    }

    /// The row for a type as the interpreter's messages name it: `String`, `char`, `Vec`.
    pub fn on_value_type(&self, ty: &str, name: &str) -> Option<&RemovedMethod> {
        self.on_type(if ty == "char" { "Char" } else { ty }, name)
    }

    /// The first row of a removed method called `name`, whatever its type: for a receiver whose type is not known.
    pub fn named(&self, name: &str) -> Option<&RemovedMethod> {
        self.rows.iter().find(|m| m.name == name)
    }
}

impl RemovedMethod {
    /// The type as a program writes it.
    fn owner(&self) -> &str {
        match self.on.as_str() {
            "String" => "string",
            "Char" => "char",
            on => on,
        }
    }

    pub fn message(&self) -> String {
        format!(
            "`{}` has no method `{}`: it was removed from the standard library",
            self.owner(),
            self.name
        )
    }

    pub fn help(&self) -> String {
        format!("write {}", self.say)
    }

    /// The replacement of `.name(args)` for a call with these arguments, when the row gives one for that many.
    pub fn rewrite(&self, args: &[&str]) -> Option<String> {
        let one = args.join(", ");
        let args = if self.write.as_ref()?.matches('{').count() == 1 && !one.is_empty() {
            &[one.as_str()]
        } else {
            args
        };
        let mut out = String::new();
        let mut used = 0;
        let mut rest = self.write.as_deref()?;
        while let Some(open) = rest.find('{') {
            let close = open + rest[open..].find('}')?;
            out.push_str(&rest[..open]);
            out.push_str(args.get(rest[open + 1..close].parse::<usize>().ok()?)?);
            used += 1;
            rest = &rest[close + 1..];
        }
        out.push_str(rest);
        (used == args.len()).then_some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_method_is_found_by_the_type_it_was_on() {
        let removed = RemovedMethods::load();
        assert_eq!(
            removed
                .on_type("String", "substring")
                .map(|m| m.name.as_str()),
            Some("substring")
        );
        assert!(removed.on_type("Vec", "substring").is_none());
        assert!(
            removed.on_type("String", "trim").is_none(),
            "a declared method has no row"
        );
        assert!(removed.named("substring").is_some());
        assert!(
            removed.on_value_type("String", "substring").is_some()
                && removed.on_value_type("char", "len_utf8").is_some()
        );
    }

    #[test]
    fn a_rewrite_needs_every_argument() {
        let removed = RemovedMethods::load();
        let m = removed.on_type("String", "substring").expect("a row");
        assert_eq!(
            m.rewrite(&["1", "s.len()"]).as_deref(),
            Some("[1..s.len()]")
        );
        assert_eq!(m.rewrite(&["1"]), None);
        assert_eq!(m.rewrite(&["1", "2", "3"]), None);
        let by = removed.on_type("Vec", "sort_unstable_by").expect("a row");
        assert_eq!(
            by.rewrite(&["|a", "b| b.cmp(a)"]).as_deref(),
            Some(".sort_by(|a, b| b.cmp(a))"),
            "one closure"
        );
        assert_eq!(by.rewrite(&[]), None);
    }

    #[test]
    fn a_row_without_methods_names_none() {
        let text = "methods = []\nremoved = [\n  { id = \"R1\", form = \"x\" },\n  { id = \"R2\", methods = [{ on = \"Vec\", name = \"gone\", say = \"`y`\" }] },\n]\n";
        let rows = RemovedMethods::parse(text).rows;
        assert_eq!(rows.len(), 1);
        assert_eq!((rows[0].on.as_str(), rows[0].rewrite(&[])), ("Vec", None));
    }
}
