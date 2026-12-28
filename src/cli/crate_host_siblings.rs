//! Links between the Rust halves of Windjammer packages in the crate host
//! (docs/design/interp-package-rust-half.md, "A Rust half that uses another package's Rust half").
//!
//! A package's hand-written Rust may use the hand-written Rust of a package its `Cargo.toml`
//! declares (`use b::ffi::b_answer;`). The host mounts each package's Rust in a generated crate
//! `wj_pkg_<crate>`, so the declared dependency becomes a dependency on the sibling's generated
//! crate, under the name the Rust writes. What the sibling offers is what its own library root
//! declares: public modules that are Rust files, and `pub use` items over them. A sibling without
//! any `.wj` file is an ordinary crate, and its own library root is the root here too.

use super::crate_host_pkg::{is_build_output, rs_files, Half, PkgHalves};
use proc_macro2::{Delimiter, TokenStream, TokenTree};
use quote::ToTokens;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// What a Rust file takes from the root of one crate.
#[derive(Default, Debug, PartialEq, Eq)]
struct Taken {
    /// The names after `krate::`.
    names: BTreeSet<String>,
    /// The crate itself or a glob over it (`use krate;`, `use krate as k;`, `use krate::*`).
    all: bool,
}

/// What `text` takes from each crate root in `krates`: every path that starts with one of them, in
/// items, bodies and macro arguments. `None` when the file is not Rust.
fn taken_from(text: &str, krates: &BTreeSet<&str>) -> Option<BTreeMap<String, Taken>> {
    let mut out = BTreeMap::new();
    walk(text.parse().ok()?, krates, &mut out);
    Some(out)
}

fn walk(tokens: TokenStream, krates: &BTreeSet<&str>, out: &mut BTreeMap<String, Taken>) {
    let toks: Vec<TokenTree> = tokens.into_iter().collect();
    let sep = |i: usize| is_punct(toks.get(i), ':') && is_punct(toks.get(i + 1), ':');
    let word = |i: usize, w: &str| matches!(toks.get(i), Some(TokenTree::Ident(id)) if id == w);
    let mut i = 0;
    while i < toks.len() {
        if is_punct(toks.get(i), '#') && is_cfg_test(toks.get(i + 1)) {
            i = end_of_item(&toks, i + 2);
            continue;
        }
        let name = match &toks[i] {
            TokenTree::Group(g) => {
                walk(g.stream(), krates, out);
                String::new()
            }
            TokenTree::Ident(id) => id.to_string(),
            _ => String::new(),
        };
        if krates.contains(name.as_str()) {
            // `::b` names the crate; in `x::b` it is an item of `x`
            let absolute = i >= 2 && sep(i - 2);
            let before = if absolute {
                i.checked_sub(3)
            } else {
                i.checked_sub(1)
            };
            let inside = absolute
                && before.is_some_and(|p| match &toks[p] {
                    TokenTree::Ident(id) => id != "use",
                    t => is_punct(Some(t), '>'),
                });
            let imported = before.is_some_and(|p| {
                word(p, "use") || (word(p, "crate") && p > 0 && word(p - 1, "extern"))
            });
            if !inside && sep(i + 1) {
                let taken = out.entry(name).or_default();
                match toks.get(i + 3) {
                    Some(TokenTree::Group(g)) if g.delimiter() == Delimiter::Brace => {
                        for tree in split_commas(g.stream()) {
                            take_head(tree.first(), taken);
                        }
                    }
                    head => take_head(head, taken),
                }
            } else if !inside && imported {
                out.entry(name).or_default().all = true;
            }
        }
        i += 1;
    }
}

/// The first token of a path below the crate root: an item, or the root itself (`self`, `*`).
fn take_head(head: Option<&TokenTree>, taken: &mut Taken) {
    match head {
        Some(TokenTree::Ident(id)) if id != "self" => {
            taken.names.insert(id.to_string());
        }
        Some(_) => taken.all = true,
        None => {}
    }
}

fn is_punct(t: Option<&TokenTree>, c: char) -> bool {
    matches!(t, Some(TokenTree::Punct(p)) if p.as_char() == c)
}

/// `[cfg(test)]`, the brackets of an attribute whose item no host builds.
fn is_cfg_test(t: Option<&TokenTree>) -> bool {
    let Some(TokenTree::Group(g)) = t else {
        return false;
    };
    g.delimiter() == Delimiter::Bracket
        && g.stream()
            .to_string()
            .split_whitespace()
            .collect::<String>()
            == "cfg(test)"
}

/// The index after the item that starts at `from`: past its body, or past its `;`.
fn end_of_item(toks: &[TokenTree], from: usize) -> usize {
    let is_end = |t: &TokenTree| match t {
        TokenTree::Group(g) => g.delimiter() == Delimiter::Brace,
        t => is_punct(Some(t), ';'),
    };
    toks[from.min(toks.len())..]
        .iter()
        .position(is_end)
        .map_or(toks.len(), |n| from + n + 1)
}

fn split_commas(tokens: TokenStream) -> Vec<Vec<TokenTree>> {
    let mut out = vec![Vec::new()];
    for t in tokens {
        if is_punct(Some(&t), ',') {
            out.push(Vec::new());
        } else {
            out.last_mut().expect("starts with one").push(t);
        }
    }
    out
}

/// A Windjammer package that a Rust half's `Cargo.toml` declares as a path dependency.
struct Sibling {
    /// The crate name the Rust writes.
    name: String,
    dir: PathBuf,
    cargo: toml::Value,
    optional: bool,
    /// Does the declaration ask for features?
    features: bool,
}

fn siblings(half: &Half) -> Vec<Sibling> {
    let Some(deps) = half.cargo.get("dependencies").and_then(|d| d.as_table()) else {
        return Vec::new();
    };
    let sibling = |(key, spec): (&String, &toml::Value)| {
        let dir = half.dir.join(spec.get("path")?.as_str()?);
        if key == "windjammer-runtime" || !dir.join("wj.toml").is_file() {
            return None;
        }
        // a package without a `Cargo.toml` has no Rust half to link
        let cargo: toml::Value = std::fs::read_to_string(dir.join("Cargo.toml"))
            .ok()?
            .parse()
            .ok()?;
        // Cargo's rule: a renamed dependency is named by its key, any other by its library target
        let name = if spec.get("package").is_some() {
            key.replace('-', "_")
        } else {
            library_name(&cargo).unwrap_or_else(|| key.replace('-', "_"))
        };
        let flag = |k: &str| spec.get(k).and_then(|v| v.as_bool()).unwrap_or(false);
        let features = spec.get("features").and_then(|f| f.as_array());
        Some(Sibling {
            name,
            dir: canonical(&dir),
            cargo,
            optional: flag("optional"),
            features: features.is_some_and(|f| !f.is_empty()),
        })
    };
    deps.iter().filter_map(sibling).collect()
}

fn library_name(cargo: &toml::Value) -> Option<String> {
    let of = |table: &str| {
        cargo
            .get(table)?
            .get("name")?
            .as_str()
            .map(|n| n.replace('-', "_"))
    };
    of("lib").or_else(|| of("package"))
}

fn canonical(dir: &Path) -> PathBuf {
    std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf())
}

/// Link every half that uses another package's Rust to that package's crate, adding to the sibling
/// what is used of it. A sibling's own files are looked at in turn.
pub(super) fn link(halves: &mut Vec<Half>, out: &mut PkgHalves) {
    let mut todo: Vec<(usize, PathBuf)> = Vec::new();
    for (i, half) in halves.iter().enumerate() {
        todo.extend(half.inputs.iter().map(|f| (i, f.clone())));
    }
    while let Some((user, file)) = todo.pop() {
        let declared = siblings(&halves[user]);
        if declared.is_empty() {
            continue;
        }
        let names: BTreeSet<&str> = declared.iter().map(|s| s.name.as_str()).collect();
        let text = std::fs::read_to_string(&file).unwrap_or_default();
        let Some(mut taken) = taken_from(&text, &names) else {
            continue;
        };
        for sibling in &declared {
            let Some(taken) = taken.remove(&sibling.name) else {
                continue;
            };
            let at = half_of(halves, sibling);
            let (added, refused) = offer(&mut halves[at], &taken);
            todo.extend(added.into_iter().map(|f| (at, f)));
            for (item, why) in refused {
                warn(
                    out,
                    format!(
                        "`{}` uses `{}::{item}`: {why}",
                        file.display(),
                        sibling.name
                    ),
                );
                halves[user].refused.insert(sibling.name.clone());
            }
            let defaults = sibling.cargo.get("features").and_then(|f| f.get("default"));
            if sibling.features
                || defaults
                    .and_then(|d| d.as_array())
                    .is_some_and(|d| !d.is_empty())
            {
                warn(
                    out,
                    format!(
                        "the crate host builds the Rust half of `{}` without its Cargo features",
                        sibling.name
                    ),
                );
            }
            let optional = if sibling.optional {
                ", optional = true"
            } else {
                ""
            };
            let line = format!(
                "{} = {{ package = {:?}, path = {:?}{optional} }}",
                sibling.name,
                halves[at].dir_name,
                format!("../{}", halves[at].dir_name)
            );
            halves[user].links.insert(sibling.name.clone(), line);
        }
    }
}

fn warn(out: &mut PkgHalves, note: String) {
    if !out.notes.contains(&note) {
        out.notes.push(note);
    }
}

/// The half of the sibling's package: one the program already has, or a new one that serves nothing
/// to the interpreter and exists to be linked.
fn half_of(halves: &mut Vec<Half>, sibling: &Sibling) -> usize {
    if let Some(i) = halves.iter().position(|h| canonical(&h.dir) == sibling.dir) {
        return i;
    }
    let base = format!(
        "wj_pkg_{}",
        library_name(&sibling.cargo).unwrap_or(sibling.name.clone())
    );
    let free = |n: &String| halves.iter().all(|h| &h.dir_name != n);
    let dir_name = std::iter::once(base.clone())
        .chain((2..).map(|n| format!("{base}_{n}")))
        .find(free)
        .expect("a free name");
    halves.push(Half::new(
        dir_name,
        sibling.dir.clone(),
        sibling.cargo.clone(),
    ));
    halves.len() - 1
}

/// Add to `half` what `taken` names of it. Returns the files that came with it, and each name the
/// host cannot give with the reason.
fn offer(half: &mut Half, taken: &Taken) -> (Vec<PathBuf>, Vec<(String, String)>) {
    if half.root.is_some() {
        return (Vec::new(), Vec::new());
    }
    let lib = half.library_root();
    if crate::package::own_rust::wj_files(&half.dir).is_empty() {
        half.root = Some(lib.clone());
        let mut files = vec![lib.clone()];
        for (_, file) in crate::package::own_rust::rust_modules(&lib) {
            module_files(&file, &mut files);
        }
        half.inputs.clone_from(&files);
        return (files, Vec::new());
    }
    let root = Root::read(&lib);
    let mut added = Vec::new();
    let mut refused = Vec::new();
    let every: BTreeSet<String> = if taken.all {
        root.public_names()
    } else {
        BTreeSet::new()
    };
    let mut mount = |half: &mut Half, module: &Module| {
        if half.mounted.insert(module.name.clone()) {
            half.lib_rs.push_str(&module.item());
            let before = half.inputs.len();
            module_files(&module.file, &mut half.inputs);
            added.extend_from_slice(&half.inputs[before..]);
        }
    };
    let reexport = |half: &mut Half, re: &Reexport, mount: &mut dyn FnMut(&mut Half, &Module)| {
        let module = root.modules.iter().find(|m| m.name == re.module);
        let Some(module) = module.filter(|m| !is_build_output(&m.file)) else {
            return false;
        };
        mount(half, module);
        if half.mounted.insert(re.item.clone()) {
            half.lib_rs.push_str(&re.item);
            half.lib_rs.push('\n');
        }
        true
    };
    for name in taken.names.iter().chain(&every) {
        let refusal = if let Some(module) = root.modules.iter().find(|m| &m.name == name) {
            if !module.public {
                format!("`{}` declares the module without `pub`", lib.display())
            } else if is_build_output(&module.file) {
                format!(
                    "`{}` is output of the compiled build",
                    module.file.display()
                )
            } else {
                mount(half, module);
                continue;
            }
        } else if let Some(re) = root.uses.iter().find(|u| u.names.contains(name)) {
            if reexport(half, re, &mut mount) {
                continue;
            }
            format!(
                "`{}` re-exports it from a module that is not Rust",
                lib.display()
            )
        } else if root.uses.iter().any(|u| u.glob) {
            // a glob may give the name: rustc decides, with every glob in place
            for re in root.uses.iter().filter(|u| u.glob) {
                reexport(half, re, &mut mount);
            }
            continue;
        } else {
            format!(
                "no public Rust module or `pub use` of `{}` has that name",
                lib.display()
            )
        };
        refused.push((name.clone(), refusal));
    }
    (added, refused)
}

/// The files of a module mounted from `file`.
fn module_files(file: &Path, out: &mut Vec<PathBuf>) {
    let mut found = vec![file.to_path_buf()];
    if file.file_name().is_some_and(|n| n == "mod.rs") {
        file.parent()
            .into_iter()
            .for_each(|d| rs_files(d, &mut found));
    } else {
        rs_files(&file.with_extension(""), &mut found);
    }
    for f in found {
        if !out.contains(&f) {
            out.push(f);
        }
    }
}

/// A `mod x;` of a library root whose body is a Rust file.
struct Module {
    name: String,
    file: PathBuf,
    public: bool,
    /// Its `#[cfg(..)]` attributes, as written.
    cfg: String,
}

impl Module {
    fn item(&self) -> String {
        format!(
            "{}#[path = {:?}]\npub mod {};\n",
            self.cfg,
            self.file.display().to_string(),
            self.name
        )
    }
}

/// A `pub use` of a library root over one of its modules.
struct Reexport {
    /// The names it gives the root.
    names: BTreeSet<String>,
    /// Does it end in `*`?
    glob: bool,
    module: String,
    item: String,
}

/// What a library root declares by hand.
struct Root {
    modules: Vec<Module>,
    uses: Vec<Reexport>,
}

impl Root {
    fn read(lib: &Path) -> Root {
        let files: BTreeMap<String, PathBuf> = crate::package::own_rust::rust_modules(lib)
            .into_iter()
            .collect();
        let text = std::fs::read_to_string(lib).unwrap_or_default();
        let items = syn::parse_file(&text).map(|f| f.items).unwrap_or_default();
        let mut root = Root {
            modules: Vec::new(),
            uses: Vec::new(),
        };
        for item in &items {
            match item {
                syn::Item::Mod(m) if m.content.is_none() => {
                    let name = m.ident.to_string();
                    let Some(file) = files.get(&name).cloned() else {
                        continue;
                    };
                    let cfg = m.attrs.iter().filter(|a| a.path().is_ident("cfg"));
                    root.modules.push(Module {
                        name,
                        file,
                        public: matches!(m.vis, syn::Visibility::Public(_)),
                        cfg: cfg.map(|a| format!("{}\n", a.to_token_stream())).collect(),
                    });
                }
                syn::Item::Use(u) if matches!(u.vis, syn::Visibility::Public(_)) => {
                    if let Some((module, mut names)) = reexported(&u.tree) {
                        let item = u.to_token_stream().to_string();
                        root.uses.push(Reexport {
                            glob: names.remove("*"),
                            names,
                            module,
                            item,
                        });
                    }
                }
                _ => {}
            }
        }
        root
    }

    /// Every name a glob over the root can bring that is hand-written Rust.
    fn public_names(&self) -> BTreeSet<String> {
        let rust = |m: &&Module| !is_build_output(&m.file);
        let modules = self.modules.iter().filter(rust).filter(|m| m.public);
        let over_rust =
            |u: &&Reexport| self.modules.iter().filter(rust).any(|m| m.name == u.module);
        // `*` stands for the names of the glob re-exports
        let uses = self.uses.iter().filter(over_rust);
        let globs = uses.clone().any(|u| u.glob).then(|| "*".to_string());
        modules
            .map(|m| m.name.clone())
            .chain(uses.flat_map(|u| u.names.iter().cloned()))
            .chain(globs)
            .collect()
    }
}

/// The module a `pub use` starts in and the names it gives, `*` for a glob.
fn reexported(tree: &syn::UseTree) -> Option<(String, BTreeSet<String>)> {
    fn names(tree: &syn::UseTree, out: &mut BTreeSet<String>) {
        match tree {
            syn::UseTree::Path(p) => names(&p.tree, out),
            syn::UseTree::Name(n) => {
                out.insert(n.ident.to_string());
            }
            syn::UseTree::Rename(r) => {
                out.insert(r.rename.to_string());
            }
            syn::UseTree::Group(g) => g.items.iter().for_each(|t| names(t, out)),
            syn::UseTree::Glob(_) => {
                out.insert("*".to_string());
            }
        }
    }
    let syn::UseTree::Path(p) = tree else {
        return None;
    };
    if p.ident == "crate" || p.ident == "self" {
        return reexported(&p.tree);
    }
    let mut out = BTreeSet::new();
    names(&p.tree, &mut out);
    Some((p.ident.to_string(), out))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn taken(text: &str) -> BTreeMap<String, Taken> {
        taken_from(text, &BTreeSet::from(["b", "c"])).expect("Rust")
    }

    fn names(text: &str) -> Vec<String> {
        let mut found = taken(text);
        let b = found.remove("b").unwrap_or_default();
        assert!(!b.all, "{text}");
        b.names.into_iter().collect()
    }

    #[test]
    fn paths_imports_and_macro_arguments_name_a_sibling() {
        assert_eq!(names("use b::ffi::answer;"), ["ffi"]);
        assert_eq!(names("use ::b::ffi;"), ["ffi"]);
        assert_eq!(names("use b::{ffi::{x, y}, top as t};"), ["ffi", "top"]);
        assert_eq!(
            names("fn f(k: b::Key) -> i64 { ::b::one() }"),
            ["Key", "one"]
        );
        assert_eq!(names("fn f() { println!(\"{}\", b::two()); }"), ["two"]);
        assert_eq!(names("type T = Vec<b::Key>;"), ["Key"]);
        assert_eq!(taken("use b::x; use c::y;").len(), 2);
    }

    #[test]
    fn the_crate_itself_takes_everything() {
        for text in [
            "use b;",
            "use b as k;",
            "use b::*;",
            "use b::{self, x};",
            "extern crate b;",
        ] {
            assert!(taken(text)["b"].all, "{text}");
        }
    }

    #[test]
    fn another_thing_of_the_same_name_is_not_the_sibling() {
        for text in [
            "use crate::b::x;",
            "fn f() -> i64 { self::b::x() }",
            "fn f(b: i64) -> i64 { b + 1 }",
            "// b::x\nconst S: &str = \"b::x\";",
            "#[cfg(test)]\nmod tests { use b::x; }",
            "#[cfg(test)]\nuse b::x;",
        ] {
            assert!(taken(text).is_empty(), "{text}");
        }
        assert_eq!(names("#[cfg(test)]\nuse b::x;\nuse b::y;"), ["y"]);
    }
}
