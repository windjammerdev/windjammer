//! What the resolver says a file's names mean: [`apply`](super::apply) decides every rewrite by these facts, never by
//! how the text reads. The file is parsed and resolved as one program (`resolve::resolve_program`, the same resolution
//! `wj check` judges std calls by); a file that does not parse or resolve has no facts, and then every site a rule
//! names is reported as a note instead of rewritten.

use super::{last, Rule};
use crate::resolve::{
    self, is_always_available, Binding, CallKind, Found, Ns, ParsedFile, Reason, Res, UseDecl,
};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

/// The resolver's answers for one file.
pub(super) struct Facts {
    /// Every free and path call by its written callee (`assert_gte`, `testing::assert_eq`; a module function called
    /// `m.f(..)` is `m::f`): what each call resolved to. A path the resolver reports by its module (`std::testing` for
    /// `testing::assert_eq`) is completed to the function (`std::testing::assert_eq`).
    pub calls: HashMap<String, Vec<Res>>,
    /// The root module's imports.
    pub uses: Vec<UseDecl>,
    /// Every name the program declares, in any of its modules.
    pub declared: HashSet<String>,
    /// What each asked-for name means as a module or type in the root module.
    pub heads: HashMap<String, Vec<Found>>,
}

/// How one site of a rule is to be treated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Verdict {
    /// The site is the std item the rule names.
    Rewrite,
    /// The site is something else (the program's own function, a local, another library's import).
    Keep,
    /// Not known: reported, never guessed.
    Unsure,
}

/// Parse and resolve `src`; `heads` are the names whose module or type meaning in the root module is wanted.
pub(super) fn facts(src: &str, heads: &[String]) -> Option<Facts> {
    let (source, heads) = (src.to_string(), heads.to_vec());
    // the lexer and the resolver may panic on malformed input: that is "no facts", never a crash of `wj fix`
    std::panic::catch_unwind(move || {
        let tokens = crate::lexer::Lexer::new(&source).tokenize_with_locations();
        let mut parser = crate::parser::Parser::new_with_source(
            tokens,
            "<migration>".to_string(),
            source.clone(),
        );
        let program = parser.parse().ok()?;
        let files = [ParsedFile::new(
            Vec::new(),
            PathBuf::from("<migration>"),
            &program,
        )];
        let resolved = resolve::resolve_program(&files);
        let mut calls: HashMap<String, Vec<Res>> = HashMap::new();
        for c in &resolved.calls {
            if !matches!(c.kind, CallKind::Free | CallKind::Path) {
                continue;
            }
            let res = match &c.res {
                Res::Unresolved(Reason::External(p)) => {
                    Res::Unresolved(Reason::External(full(p, &c.callee)))
                }
                other => other.clone(),
            };
            calls.entry(c.callee.clone()).or_default().push(res);
        }
        let scopes = &resolved.collected;
        let uses = scopes
            .modules
            .get(&scopes.root)
            .map(|m| m.uses.clone())
            .unwrap_or_default();
        let declared = scopes
            .modules
            .values()
            .flat_map(|m| m.items.keys().cloned())
            .collect();
        let lookups = resolve::Lookups::new(scopes);
        let heads = heads
            .into_iter()
            .map(|h| {
                let found = lookups.lookup(scopes.root, &h, Ns::Type);
                (h, found)
            })
            .collect();
        Some(Facts {
            calls,
            uses,
            declared,
            heads,
        })
    })
    .ok()
    .flatten()
}

/// The full path of a call the resolver placed outside the program at `external`: `std::testing` for the callee
/// `testing::assert_eq` is `std::testing::assert_eq`; a path that already ends in the function is itself.
fn full(external: &str, callee: &str) -> String {
    let name = last(callee);
    if external == name || external.ends_with(&format!("::{name}")) {
        return external.to_string();
    }
    match callee.split_once("::") {
        Some((_, rest)) => format!("{external}::{rest}"),
        None => external.to_string(),
    }
}

/// `path` with every [`Rule::Module`] of `rules` applied (`std::testing::assert_eq` -> `std::test::assert_eq`).
pub(super) fn canonical(rules: &[Rule], path: &str) -> String {
    for r in rules {
        if let Rule::Module { from, to, .. } = r {
            if path == from {
                return to.clone();
            }
            if let Some(rest) = path
                .strip_prefix(from.as_str())
                .and_then(|r| r.strip_prefix("::"))
            {
                return format!("{to}::{rest}");
            }
        }
    }
    path.to_string()
}

impl Facts {
    /// Whether a root `use` binds `name` by name (`use mylib::assert_gte`, `use mylib`, `use a::b as name`).
    pub fn imports_by_name(&self, name: &str) -> bool {
        self.uses
            .iter()
            .any(|u| u.binding == Binding::Named(name.to_string()))
    }

    /// Whether a root `use` imports the module `path` under its own name (`use std::encoding`).
    pub fn imports_module(&self, path: &str) -> bool {
        let segs: Vec<&str> = path.split("::").collect();
        self.uses.iter().any(|u| {
            u.segments
                .iter()
                .map(String::as_str)
                .eq(segs.iter().copied())
                && u.binding == Binding::Named(last(path).to_string())
        })
    }

    /// The verdict for the calls written `key`, renaming std's `from` to `to`, at `sites` places in the text: every call
    /// must be `from`, and the text must not hold more such calls than the resolver saw (`apply` sees code the
    /// resolver may not, never the other way round), or the sites are not known.
    pub fn rename(&self, rules: &[Rule], key: &str, from: &str, to: &str, sites: usize) -> Verdict {
        let Some(calls) = self.calls.get(key) else {
            return Verdict::Unsure;
        };
        if sites > calls.len() {
            return Verdict::Unsure;
        }
        agree(calls.iter().map(|res| self.call(rules, key, res, from, to)))
    }

    /// One resolved call of the written `key`, for the rename of std's `from` to `to`.
    fn call(&self, rules: &[Rule], key: &str, res: &Res, from: &str, to: &str) -> Verdict {
        match res {
            Res::Prim(p) if p == from => Verdict::Rewrite,
            Res::Prim(_) | Res::Def(_) | Res::Local(_) | Res::MethodCandidates(_) => Verdict::Keep,
            Res::Ambiguous(_) => Verdict::Unsure,
            Res::Unresolved(Reason::External(p)) => {
                if canonical(rules, p) == from {
                    Verdict::Rewrite
                } else if p.starts_with("std::") {
                    Verdict::Keep
                } else if key.contains("::") || self.imports_by_name(key) {
                    // another library's item, named by its path or imported by its name
                    Verdict::Keep
                } else {
                    // a bare name a glob import may provide: the glob's library or std, not known which
                    Verdict::Unsure
                }
            }
            // a bare name nothing in scope declares is std's own (the removed std spelling was global), when the
            // new spelling is global too
            Res::Unresolved(Reason::NotFound(_))
                if !key.contains("::")
                    && super::owner_path(from).is_none()
                    && is_always_available(last(to), Ns::Value) =>
            {
                Verdict::Rewrite
            }
            // a type of the program without that function
            Res::Unresolved(Reason::NoAssocItem(_)) => Verdict::Keep,
            Res::Unresolved(_) => Verdict::Unsure,
        }
    }

    /// The verdict for the module head of the calls written `key` (`testing` in `testing::assert_eq`), renaming the std
    /// module `from`, at `sites` places in the text.
    pub fn head_of_calls(&self, key: &str, from: &str, sites: usize) -> Option<Verdict> {
        let calls = self.calls.get(key)?;
        if sites > calls.len() {
            return Some(Verdict::Unsure);
        }
        let head = key.split("::").next().unwrap_or(key);
        Some(agree(calls.iter().map(|res| match res {
            Res::Unresolved(Reason::External(p)) if p.starts_with(&format!("{from}::")) => {
                Verdict::Rewrite
            }
            Res::Unresolved(Reason::External(p))
                if p.starts_with("std::") || self.imports_by_name(head) =>
            {
                Verdict::Keep
            }
            Res::Def(_)
            | Res::Local(_)
            | Res::Prim(_)
            | Res::Unresolved(Reason::NoAssocItem(_)) => Verdict::Keep,
            _ => Verdict::Unsure,
        })))
    }

    /// The verdict for the name `head` written before `::` where no call says what it is (`testing::Kind`, a `use`):
    /// what it means in the root module.
    pub fn head(&self, head: &str, from: &str) -> Verdict {
        let found = self.heads.get(head).map(Vec::as_slice).unwrap_or_default();
        if found.is_empty() {
            return Verdict::Unsure;
        }
        if found.iter().any(|f| matches!(f, Found::Def(_))) {
            return Verdict::Keep;
        }
        agree(found.iter().map(|f| match f {
            Found::External(p) if p.join("::") == from => Verdict::Rewrite,
            Found::External(p)
                if p.first().is_some_and(|s| s == "std") || self.imports_by_name(head) =>
            {
                Verdict::Keep
            }
            _ => Verdict::Unsure,
        }))
    }

    /// `Owner.name(..)` (`String.from_utf8(b)`): the prelude type `Owner` unless the program declares its own.
    pub fn owner_dot(&self, owner: &str) -> Verdict {
        if self.declared.contains(owner) {
            Verdict::Keep
        } else if resolve::is_prelude_type(owner) {
            Verdict::Rewrite
        } else {
            Verdict::Unsure
        }
    }
}

/// One verdict for several: all agree, or not known.
fn agree(mut verdicts: impl Iterator<Item = Verdict>) -> Verdict {
    let Some(first) = verdicts.next() else {
        return Verdict::Unsure;
    };
    if verdicts.all(|v| v == first) {
        first
    } else {
        Verdict::Unsure
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_module_path_is_completed_to_its_function() {
        assert_eq!(
            full("std::testing", "testing::assert_eq"),
            "std::testing::assert_eq"
        );
        assert_eq!(
            full("std::testing::assert_eq", "std::testing::assert_eq"),
            "std::testing::assert_eq"
        );
        assert_eq!(
            full("std::test::assert_gte", "assert_gte"),
            "std::test::assert_gte"
        );
        assert_eq!(full("mylib", "mylib::assert_gte"), "mylib::assert_gte");
    }

    #[test]
    fn the_resolver_reports_what_each_written_call_means() {
        let src = "use std::testing\nuse mylib::assert_lte\n\nfn own() {}\n\nfn t() {\n    assert_gte(1, 2)\n    assert_lte(1, 2)\n    testing::assert_eq(1, 1)\n    own()\n}\n";
        let f = facts(src, &["testing".to_string()]).expect("parses and resolves");
        assert!(
            matches!(
                f.calls["assert_gte"].as_slice(),
                [Res::Unresolved(Reason::NotFound(_))]
            ),
            "{:?}",
            f.calls["assert_gte"]
        );
        assert_eq!(
            f.calls["assert_lte"],
            vec![Res::Unresolved(Reason::External(
                "mylib::assert_lte".into()
            ))]
        );
        assert_eq!(
            f.calls["testing::assert_eq"],
            vec![Res::Unresolved(Reason::External(
                "std::testing::assert_eq".into()
            ))]
        );
        assert!(matches!(f.calls["own"].as_slice(), [Res::Def(_)]));
        assert_eq!(
            f.heads["testing"],
            vec![Found::External(vec!["std".into(), "testing".into()])]
        );
        assert!(
            f.imports_by_name("assert_lte")
                && f.imports_module("std::testing")
                && !f.imports_module("std::encoding")
        );
    }

    #[test]
    fn a_file_that_does_not_parse_has_no_facts() {
        assert!(facts("fn t( {", &[]).is_none());
    }
}
