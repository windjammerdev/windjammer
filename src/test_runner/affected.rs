//! `wj test --affected [--base REV]`: keep the tests that reach a definition changed since `REV` (default `HEAD`).
//!
//! The change set is git's: the files that differ between `REV` and the work tree, untracked files included. Each
//! changed `.wj` file is parsed on both sides and its definitions are compared by [`super::def_hash`], so a comment or
//! layout edit changes nothing. A test is kept when its own file changed, when its reach ([`super::reach`]) holds a
//! changed definition, or when its reach is unknown.
//!
//! The selection fails closed. When the change set cannot be mapped to definitions, every test is kept and the run
//! says why: no git work tree, a shallow clone, an unknown revision, a changed file that is not a `.wj` source of the
//! tested programs (a manifest, std, a deleted file), a file that does not parse, a change outside any definition (an
//! import, a module, a macro, an impl header), a removed or renamed definition, a changed constant or static, or a
//! changed definition the reach index does not know.
//!
//! Doctests are not test functions and have no reach: [`doctests_why`] runs every one of them whenever anything changed
//! since the base, and whenever the change set cannot be computed.
//!
//! The change set is the repository's work tree. It does not see ignored files, inputs outside the repository (a path
//! dependency or data file elsewhere) or an upgrade of `wj` and its standard library; after one of those, run the
//! whole suite.

use super::reach::ReachIndex;
use super::test_extraction::TestFunction;
use crate::parser::{Item, Program};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

/// What `--affected` decided for a set of tests.
pub(crate) enum Affected {
    /// Per test, in order: why it is kept, or `None` when nothing it reaches changed.
    Selected(Vec<Option<String>>),
    /// The change set could not be mapped to definitions: every test runs, for this reason.
    Everything(String),
}

/// Decide, for each of `tests`, whether a change since `base` can affect it. `start` is where the git work tree is
/// looked for (the tested path, or the directory holding it).
pub(crate) fn select(tests: &[&TestFunction], base: &str, start: &Path) -> Affected {
    match changed(tests, base, start) {
        Ok((index, changes)) => {
            Affected::Selected(tests.iter().map(|t| changes.why(&index, t)).collect())
        }
        Err(reason) => Affected::Everything(reason),
    }
}

/// Why `--affected` runs the doctests: `None` only when git shows nothing changed since `base` (no file differs and no
/// untracked file is left unignored). A doctest has no reach to select it by, so any change runs every doctest, and so
/// does every case where the change set cannot be computed.
pub(crate) fn doctests_why(base: &str, start: &Path) -> Option<String> {
    let files = Repo::open(start, base).and_then(|repo| repo.changed_files());
    match files {
        Ok(files) if files.is_empty() => None,
        Ok(files) => Some(format!("{} file(s) changed since {base}", files.len())),
        Err(reason) => Some(reason),
    }
}

/// The definitions changed since `base`: the files they are in, and the new hash of each with its name.
#[derive(Debug, Default)]
struct Changes {
    files: HashSet<PathBuf>,
    defs: HashMap<String, String>,
}

impl Changes {
    fn why(&self, index: &ReachIndex, test: &TestFunction) -> Option<String> {
        if self.files.contains(&canon(&test.file)) {
            return Some("its file changed".into());
        }
        let Some(reach) = index.reach(test) else {
            return Some("its reach is unknown".into());
        };
        let mut reach = reach.peekable();
        if reach.peek().is_none() {
            return Some("its reach is unknown".into());
        }
        reach
            .find(|d| d.hash.as_ref().is_some_and(|h| self.defs.contains_key(h)))
            .map(|d| format!("reaches {}", d.path))
    }
}

fn changed(
    tests: &[&TestFunction],
    base: &str,
    start: &Path,
) -> Result<(ReachIndex, Changes), String> {
    let index =
        ReachIndex::build(tests).map_err(|e| format!("the reach index could not be built: {e}"))?;
    let repo = Repo::open(start, base)?;
    let mut changes = Changes::default();
    for (status, rel) in repo.changed_files()? {
        let abs = repo.top.join(&rel);
        let file = canon(&abs);
        match status {
            'A' | 'M' => {}
            'D' => return Err(format!("{rel} was deleted")),
            other => {
                return Err(format!(
                    "{rel} changed in a way --affected does not map ({other})"
                ))
            }
        }
        if !index.is_source(&file) {
            return Err(format!("{rel} is not a source of the tested programs"));
        }
        let old = if status == 'A' {
            None
        } else {
            Some(repo.show(&rel)?)
        };
        let new = std::fs::read_to_string(&abs).map_err(|e| format!("cannot read {rel}: {e}"))?;
        for (name, hash) in diff_defs(&rel, old.as_deref(), &new)? {
            if !index.knows(&hash) {
                return Err(format!(
                    "{name} in {rel} changed, but the reach index does not know it"
                ));
            }
            changes.defs.insert(hash, name);
        }
        changes.files.insert(file);
    }
    Ok((index, changes))
}

fn canon(p: &Path) -> PathBuf {
    p.canonicalize().unwrap_or_else(|_| p.to_path_buf())
}

/// A git work tree and the commit `--base` names.
struct Repo {
    top: PathBuf,
    base: String,
}

impl Repo {
    fn open(start: &Path, base: &str) -> Result<Repo, String> {
        let dir = if start.is_file() {
            start.parent().unwrap_or(Path::new("."))
        } else {
            start
        };
        let dir = if dir.as_os_str().is_empty() {
            Path::new(".")
        } else {
            dir
        };
        let top = git(dir, &["rev-parse", "--show-toplevel"])
            .map_err(|e| format!("not inside a git work tree ({e})"))?;
        let top = PathBuf::from(top.trim_end_matches(['\n', '\r']));
        if git(&top, &["rev-parse", "--is-shallow-repository"])?.trim() == "true" {
            return Err(format!(
                "the clone is shallow, so the history since {base} may be incomplete"
            ));
        }
        // a revision that looks like an option is never handed to git as one
        let resolved = (!base.starts_with('-'))
            .then(|| {
                git(
                    &top,
                    &[
                        "rev-parse",
                        "--verify",
                        "--quiet",
                        &format!("{base}^{{commit}}"),
                    ],
                )
                .ok()
            })
            .flatten()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| format!("unknown base revision {base:?}"))?;
        Ok(Repo {
            top,
            base: resolved,
        })
    }

    /// Each file that differs between the base and the work tree, staged or not, and each untracked file that is not
    /// ignored: its status (`A`, `M`, `D`, ...) and its path from the top of the work tree.
    fn changed_files(&self) -> Result<Vec<(char, String)>, String> {
        let diff = git(
            &self.top,
            &[
                "diff",
                "--no-renames",
                "--no-ext-diff",
                "--name-status",
                "-z",
                &self.base,
                "--",
            ],
        )?;
        let mut out = Vec::new();
        let mut fields = diff.split('\0').filter(|f| !f.is_empty());
        while let Some(status) = fields.next() {
            let path = fields
                .next()
                .ok_or_else(|| format!("git diff printed a status without a path: {status}"))?;
            out.push((status.chars().next().unwrap_or('?'), path.to_string()));
        }
        let untracked = git(
            &self.top,
            &["ls-files", "--others", "--exclude-standard", "-z"],
        )?;
        out.extend(
            untracked
                .split('\0')
                .filter(|f| !f.is_empty())
                .map(|f| ('A', f.to_string())),
        );
        Ok(out)
    }

    /// The text of `rel` at the base.
    fn show(&self, rel: &str) -> Result<String, String> {
        git(
            &self.top,
            &["cat-file", "blob", &format!("{}:{rel}", self.base)],
        )
    }
}

/// Run git in `dir`; its standard output, or why it failed.
fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    let out = crate::git::command(args, Some(dir))
        .output()
        .map_err(|e| format!("cannot run git: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(format!("git {}: {}", args.join(" "), err.trim()));
    }
    String::from_utf8(out.stdout)
        .map_err(|_| format!("git {} printed non-UTF-8 text", args.join(" ")))
}

/// One file's definitions, keyed by where they are declared, and the hashes of its other items in order.
#[derive(Debug, Default)]
struct Defs {
    /// key -> (name, hash, is a constant or static)
    by_key: BTreeMap<String, (String, String, bool)>,
    rest: Vec<String>,
}

/// The definitions of `file` whose hash changed between `old` (`None`: the file is new) and `new`, as (name, new hash).
/// An error names a change that cannot be mapped to definitions.
fn diff_defs(file: &str, old: Option<&str>, new: &str) -> Result<Vec<(String, String)>, String> {
    let parse = |text: &str, side: &str| {
        super::reach::parse_text(Path::new(file), text)
            .map(|p| defs_of(&p))
            .map_err(|e| format!("{file} does not parse {side}: {e}"))
    };
    let new = parse(new, "now")?;
    let old = match old {
        Some(text) => {
            let old = parse(text, "at the base")?;
            if old.rest != new.rest {
                return Err(format!(
                    "{file} has a change outside any definition (an import, a module, a macro or an impl header)"
                ));
            }
            if let Some((name, _, _)) = old
                .by_key
                .iter()
                .find(|(k, _)| !new.by_key.contains_key(*k))
                .map(|(_, v)| v)
            {
                return Err(format!("{name} was removed or renamed in {file}"));
            }
            old
        }
        // a new file: its imports name things only for its own definitions, which are all new
        None => Defs::default(),
    };
    let mut out = Vec::new();
    for (key, (name, hash, constant)) in &new.by_key {
        let before = old.by_key.get(key);
        if before.is_some_and(|(_, h, _)| h == hash) {
            continue;
        }
        if *constant || before.is_some_and(|(_, _, c)| *c) {
            return Err(format!("the constant or static {name} changed in {file}"));
        }
        out.push((name.clone(), hash.clone()));
    }
    Ok(out)
}

fn defs_of(program: &Program<'_>) -> Defs {
    let mut defs = Defs::default();
    walk(&program.items, &mut Vec::new(), &mut defs);
    defs
}

fn walk(items: &[Item<'_>], mods: &mut Vec<String>, defs: &mut Defs) {
    use super::def_hash::{fn_hash, item_hash};
    let path = |mods: &[String], name: &str| {
        mods.iter()
            .map(String::as_str)
            .chain([name])
            .collect::<Vec<_>>()
            .join("::")
    };
    for item in items {
        let (kind, name, hash, constant) = match item {
            Item::Function { decl, .. } => ("fn", path(mods, &decl.name), fn_hash(decl), false),
            Item::Struct { decl, .. } => ("struct", path(mods, &decl.name), item_hash(item), false),
            Item::Enum { decl, .. } => ("enum", path(mods, &decl.name), item_hash(item), false),
            Item::Trait { decl, .. } => ("trait", path(mods, &decl.name), item_hash(item), false),
            Item::TypeAlias { name, .. } => ("type", path(mods, name), item_hash(item), false),
            Item::Const { name, .. } => ("const", path(mods, name), item_hash(item), true),
            Item::Static { name, .. } | Item::ExternLet { name, .. } => {
                ("static", path(mods, name), item_hash(item), true)
            }
            Item::Impl { block, location } => {
                // the header (type, trait, generics, associated types) is not a definition: a change to it is a
                // change outside any definition; each method is keyed under the header it sits in
                let mut header = block.clone();
                header.functions.clear();
                let header_hash = item_hash(&Item::Impl {
                    block: header,
                    location: location.clone(),
                });
                defs.rest.push(header_hash.clone());
                let owner = match &block.trait_name {
                    Some(t) => format!("<{} as {t}>", block.type_name),
                    None => block.type_name.clone(),
                };
                for f in &block.functions {
                    let name = path(mods, &format!("{owner}::{}", f.name));
                    insert(
                        defs,
                        format!("impl {header_hash} {name}"),
                        name,
                        fn_hash(f),
                        false,
                    );
                }
                continue;
            }
            Item::Mod {
                name,
                items,
                is_public,
                location,
            } => {
                defs.rest.push(item_hash(&Item::Mod {
                    name: name.clone(),
                    items: Vec::new(),
                    is_public: *is_public,
                    location: location.clone(),
                }));
                mods.push(name.clone());
                walk(items, mods, defs);
                mods.pop();
                continue;
            }
            Item::Use { .. } | Item::Macro { .. } | Item::BoundAlias { .. } => {
                defs.rest.push(item_hash(item));
                continue;
            }
        };
        insert(defs, format!("{kind} {name}"), name, hash, constant);
    }
}

/// Add a definition; a key seen before (a duplicate declaration) gets the next free `#n` suffix, in source order.
fn insert(defs: &mut Defs, key: String, name: String, hash: String, constant: bool) {
    let mut k = key.clone();
    let mut n = 1;
    while defs.by_key.contains_key(&k) {
        n += 1;
        k = format!("{key}#{n}");
    }
    defs.by_key.insert(k, (name, hash, constant));
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str = "struct Square {\n    side: int,\n}\n\n\
                        impl Square {\n    fn area(self) -> int {\n        self.side * self.side\n    }\n}\n\n\
                        fn double(n: int) -> int {\n    n * 2\n}\n\n\
                        fn half(n: int) -> int {\n    n / 2\n}\n\n\
                        const LIMIT: int = 5\n";

    fn names(old: Option<&str>, new: &str) -> Result<Vec<String>, String> {
        diff_defs("f.wj", old, new).map(|d| d.into_iter().map(|(n, _)| n).collect())
    }

    #[test]
    fn a_body_edit_changes_that_definition_only() {
        let edited = BASE.replace("n * 2", "n * 3");
        assert_eq!(names(Some(BASE), &edited), Ok(vec!["double".to_string()]));
    }

    #[test]
    fn a_method_edit_is_named_through_its_type() {
        let edited = BASE.replace("self.side * self.side", "self.side + self.side");
        assert_eq!(
            names(Some(BASE), &edited),
            Ok(vec!["Square::area".to_string()])
        );
    }

    #[test]
    fn a_comment_or_layout_edit_changes_nothing() {
        let edited = BASE
            .replace("fn double", "// twice\nfn   double")
            .replace("n / 2\n", "n / 2 // half\n");
        assert_eq!(names(Some(BASE), &edited), Ok(vec![]));
    }

    #[test]
    fn a_new_definition_is_changed() {
        let edited = format!("{BASE}\nfn triple(n: int) -> int {{\n    n * 3\n}}\n");
        assert_eq!(names(Some(BASE), &edited), Ok(vec!["triple".to_string()]));
    }

    #[test]
    fn every_definition_of_a_new_file_is_changed_and_its_imports_are_its_own() {
        let new = "use std::math\n\nfn only() -> int {\n    1\n}\n";
        assert_eq!(names(None, new), Ok(vec!["only".to_string()]));
    }

    #[test]
    fn a_new_file_with_a_constant_is_a_constant_change() {
        let err = names(None, "const K: int = 1\n").unwrap_err();
        assert!(err.contains("the constant or static K changed"), "{err}");
    }

    #[test]
    fn what_cannot_be_mapped_to_definitions_is_an_error() {
        for (edited, want) in [
            (
                BASE.replace("LIMIT: int = 5", "LIMIT: int = 6"),
                "the constant or static LIMIT changed",
            ),
            (
                BASE.replace("fn half(n: int) -> int {\n    n / 2\n}\n", ""),
                "half was removed or renamed",
            ),
            (
                BASE.replace("fn half", "fn halve"),
                "half was removed or renamed",
            ),
            (
                format!("use std::math\n{BASE}"),
                "a change outside any definition",
            ),
            (
                BASE.replace("impl Square", "impl Clone for Square"),
                "a change outside any definition",
            ),
            (
                format!("{BASE}\nmod extra {{\n}}\n"),
                "a change outside any definition",
            ),
            (BASE.replace("n / 2", "n / "), "does not parse now"),
        ] {
            let err = names(Some(BASE), &edited).expect_err(&edited);
            assert!(err.contains(want), "{want:?} not in {err:?}");
        }
        let err = names(Some("fn ("), BASE).unwrap_err();
        assert!(err.contains("does not parse at the base"), "{err}");
    }

    #[test]
    fn a_definition_in_an_inline_module_is_named_by_its_path() {
        let base =
            "mod geometry {\n    pub fn area(w: int, h: int) -> int {\n        w * h\n    }\n}\n";
        let edited = base.replace("w * h", "h * w");
        assert_eq!(
            names(Some(base), &edited),
            Ok(vec!["geometry::area".to_string()])
        );
    }
}
