//! Calls into Rust crates checked against their signature surfaces (ADR-0026).
//!
//! For a crate with `rust/<crate>.wji`: `WJ0050` for a function the surface does not declare (and for a
//! malformed surface), `WJ0013` for a wrong argument count, `WJ0003` for a literal of the wrong kind. Calls are
//! `crate::f(..)` or `f(..)` brought in by `use crate::f` / `use crate::*`. Methods of opaque crate types (ADR-0031)
//! are checked the same way when called by path (`crate::T::m(..)`, or `T::m(..)` after `use crate::T`) or on a
//! value whose crate type is certain: a parameter, a typed closure parameter, an annotated `let`, or a `let` bound
//! to a surfaced call. A receiver is the binding that declares it in the innermost enclosing scope, so a pattern,
//! closure parameter or `let` of the same name hides it where it is in scope (anything less certain is left
//! unchecked). A bare name means, in order: an explicit `use krate::X` of its module, then the module's own items
//! and any other name a `use` brings in (`use m::{A}`, `use crate::m::T`), then a `use krate::*` (a name two globs
//! supply is left unchecked); each inline `mod` has its own imports, and a generic parameter hides an imported type. A call into a crate with no surface at all (hand-written or generated
//! into `.wj-cache`) is `W0014` with the exact `wj rust-surface` command; the effect pass still attributes it
//! (`ir::effect_facts`). Stale generated surfaces: `rust_surface_health`.
//!
//! `crates` is the test view (`package::Entry::Test`: `[dev-dependencies]` included). Whether a file may name a
//! dev-dependency is decided per file by `Entry::of_source`: from a program or library file, a `use` of or a call
//! into a crate declared only under `[dev-dependencies]` is `WJ0224` (ADR-0031, "Test-only surfaces").
//! It is reported once, where the file names the crate; calls through an imported name and methods of its values
//! are then left unchecked.

use super::front::Parsed;
use super::locate::Locator;
use super::semantic::{check_literal, walk_block, walk_expr, walk_function, Index, Visitor};
use crate::diagnostics::{Diagnostic, SourceIndex, Span};
use crate::package::entry::{dev_dependency_message, Entry};
use crate::package::rust_surface::{RustCrates, Surface};
use crate::parser::ast::core::{Expression, FunctionDecl, Item, Parameter, Pattern, Statement};
use crate::parser::ast::types::TypeParam;
use crate::parser::use_imports::imported_paths;
use crate::parser::{EnumPatternBinding, Type};
use crate::source_map::Location;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

/// Crate -> (functions called, first call site), for crates that have no surface.
type Missing = BTreeMap<String, (Vec<String>, Option<Span>)>;

pub fn run(crates: &RustCrates, idx: &Index, parsed: &[&Parsed], out: &mut Vec<Diagnostic>) {
    if crates.is_empty() {
        return;
    }
    for s in &crates.surfaces {
        surface_problems(s, out);
    }
    let mut missing = Missing::new();
    for p in parsed {
        let entry = crates.manifest.parent().map_or(Entry::Run, |root| {
            Entry::of_source(root, Path::new(&p.file))
        });
        let imports = Imports::of(crates, &p.program.items);
        let six = SourceIndex::new(p.file.clone(), &p.text);
        let mut v = Calls {
            crates,
            idx,
            imports,
            entry,
            loc: Locator::new(&six),
            macro_locs: Vec::new(),
            missing: &mut missing,
            out: &mut *out,
            generics: Vec::new(),
            scopes: Vec::new(),
            pending: HashMap::new(),
        };
        v.dev_imports(&p.program.items);
        v.items(&p.program.items);
    }
    for (krate, (fns, span)) in missing {
        let mut d = Diagnostic::warning("W0014", format!("Rust crate `{krate}` has no signature surface, so its calls are not checked"));
        if let Some(sp) = span {
            d = d.at(sp.with_label("called here"));
        }
        let pin: String = fns.iter().map(|f| format!(" --fn {f}")).collect();
        out.push(
            d.with_help(format!("generate it: `wj rust-surface {krate}` (or `wj build`, which generates it into .wj-cache/rust-surfaces/)"))
                .with_note(format!("to pin a curated copy in rust/{krate}.wji: `wj rust-surface {krate} --write{pin}`")),
        );
    }
}

fn surface_problems(s: &Surface, out: &mut Vec<Diagnostic>) {
    let file = s.path.display().to_string();
    for p in &s.problems {
        let mut d = Diagnostic::error("WJ0050", format!("invalid signature surface for Rust crate `{}`: {}", s.crate_name, p.message));
        if p.line > 0 {
            let ix = SourceIndex::new(file.clone(), &s.text);
            let loc = Some(Location { file: s.path.clone(), line: p.line, column: 1 });
            if let Some(sp) = Locator::new(&ix).word(&loc, "fn").or_else(|| Locator::new(&ix).first_use("fn")) {
                d = d.at(sp.with_label("in this declaration"));
            }
        } else {
            d = d.with_note(format!("in {file}"));
        }
        out.push(d.with_help("a surface holds body-less, non-generic `fn` declarations, e.g. `pub fn levenshtein(a: string, b: string) -> usize`"));
    }
}

/// What the bare names of one module scope mean in surfaced crates.
#[derive(Default)]
struct Imports {
    /// `use strsim::levenshtein` (alias honored): wins over everything else.
    explicit: HashMap<String, (String, String)>,
    /// The module's own items, and names a `use` brings in from elsewhere: they hide a glob.
    own: HashSet<String>,
    /// `use strsim::*`; `None` when two globs supply the name.
    globs: HashMap<String, Option<(String, String)>>,
}

impl Imports {
    fn of(crates: &RustCrates, items: &[Item<'_>]) -> Self {
        let mut out = Imports::default();
        for item in items {
            match item {
                Item::Use { path, .. } => {
                    // the functions right below the crate or module the glob names (`vs::*`, `vs::deep::*`)
                    let joined = path.join("::");
                    if let Some((head, module)) = joined.strip_suffix("*").and_then(|p| p.split_once("::")) {
                        out.add_glob(crates, head, module);
                    }
                    out.add_use(crates, std::slice::from_ref(item));
                }
                _ => {
                    if let Some(n) = item_name(item) {
                        out.own.insert(n.to_string());
                    }
                }
            }
        }
        out
    }

    /// Every name a non-glob `use` brings in (`use k::f`, `use k::{A, f}`, `use crate::m::T`, `use m::T`, aliases)
    /// hides a glob; it means a crate item only when it is `krate::name` of a Rust crate.
    fn add_use(&mut self, crates: &RustCrates, item: &[Item<'_>]) {
        for (name, path) in imported_paths(item) {
            let (head, below) = path.split_once("::").unwrap_or((path.as_str(), ""));
            let in_module = |s: &Surface| {
                s.nested.iter().any(|(n, _)| {
                    n.strip_prefix(below)
                        .is_some_and(|r| r.is_empty() || r.starts_with("::"))
                })
            };
            match crates.surface(head) {
                // a function, or the crate or module its functions are called through (`use vs as v`,
                // `use vs::deep`, `deep::low(..)`)
                Some(s) if !below.contains("::") || in_module(s) => {
                    self.explicit
                        .insert(name, (head.to_string(), below.to_string()));
                }
                None if !below.is_empty()
                    && !below.contains("::")
                    && crates.is_rust_crate(head) =>
                {
                    self.explicit
                        .insert(name, (head.to_string(), below.to_string()));
                }
                _ => {
                    self.own.insert(name);
                }
            }
        }
    }

    /// `use head::module*` (`module` is empty or ends in `::`): the functions right below it, and at the crate root its
    /// types.
    fn add_glob(&mut self, crates: &RustCrates, head: &str, module: &str) {
        let Some(s) = crates.surface(head) else {
            return;
        };
        let fns = s.free_fns().filter_map(|(path, _)| {
            path.strip_prefix(module)
                .filter(|f| !f.contains("::"))
                .map(|f| (f.to_string(), path.to_string()))
        });
        let types = s
            .types
            .iter()
            .filter(|_| module.is_empty())
            .map(|t| (t.clone(), t.clone()));
        for (n, path) in fns.chain(types) {
            let meaning = (head.to_string(), path);
            self.globs
                .entry(n)
                .and_modify(|m| {
                    if m.as_ref() != Some(&meaning) {
                        *m = None;
                    }
                })
                .or_insert(Some(meaning));
        }
    }

    fn get(&self, name: &str) -> Option<&(String, String)> {
        if let Some(m) = self.explicit.get(name) {
            return Some(m);
        }
        if self.own.contains(name) {
            return None;
        }
        self.globs.get(name)?.as_ref()
    }
}

/// Bare names imported from surfaced crates, as `(crate, item)`: what [`Imports::get`] resolves at the top level.
pub(crate) fn imports(
    crates: &RustCrates,
    items: &[Item<'_>],
) -> HashMap<String, (String, String)> {
    let i = Imports::of(crates, items);
    let mut out: HashMap<String, (String, String)> = i
        .globs
        .iter()
        .filter(|(n, _)| !i.own.contains(*n))
        .filter_map(|(n, m)| Some((n.clone(), m.clone()?)))
        .collect();
    out.extend(i.explicit);
    out
}

/// `f` below `module` (`""` for the crate itself).
fn below(module: &str, f: &str) -> String {
    if module.is_empty() {
        f.to_string()
    } else {
        format!("{module}::{f}")
    }
}

/// The name an item declares in its module's namespace.
fn item_name<'i>(item: &'i Item<'_>) -> Option<&'i str> {
    match item {
        Item::Function { decl, .. } => Some(&decl.name),
        Item::Struct { decl, .. } => Some(&decl.name),
        Item::Enum { decl, .. } => Some(&decl.name),
        Item::Trait { decl, .. } => Some(&decl.name),
        Item::Const { name, .. }
        | Item::Static { name, .. }
        | Item::ExternLet { name, .. }
        | Item::Mod { name, .. }
        | Item::BoundAlias { name, .. }
        | Item::TypeAlias { name, .. } => Some(name),
        Item::Impl { .. } | Item::Macro { .. } | Item::Use { .. } => None,
    }
}

/// A pattern's identity while it is walked: the binding a `let` or a parameter declares is typed before its pattern
/// is reached.
fn addr(p: &Pattern<'_>) -> usize {
    p as *const Pattern<'_> as usize
}

/// A crate type: `(crate, type)`.
type CrateTy = (String, String);

struct Calls<'a, 'o> {
    crates: &'a RustCrates,
    idx: &'a Index,
    imports: Imports,
    /// What the file is: a run entry never names a dev-dependency.
    entry: Entry,
    loc: Locator<'a>,
    macro_locs: Vec<Option<Location>>,
    missing: &'o mut Missing,
    out: &'o mut Vec<Diagnostic>,
    /// The generic parameters in scope: one hides an imported type of the same name.
    generics: Vec<Vec<String>>,
    /// Local bindings, one map per scope (innermost last): the crate type of a binding when it is certain, `None` for
    /// any other binding.
    scopes: Vec<HashMap<String, Option<CrateTy>>>,
    /// The crate type of a `let` or parameter pattern not yet reached, by `addr`.
    pending: HashMap<usize, CrateTy>,
}

impl Calls<'_, '_> {
    /// Is `krate` a dev-dependency this file may not name?
    fn refuses(&self, krate: &str) -> bool {
        !self.entry.sees_dev_dependencies() && self.crates.is_dev_only(krate)
    }

    fn dev_dependency(&mut self, krate: &str, span: Option<Span>, label: &str) {
        let mut d = Diagnostic::error(
            "WJ0224",
            dev_dependency_message(krate, &self.crates.manifest),
        );
        if let Some(sp) = span {
            d = d.at(sp.with_label(label.to_string()));
        }
        self.out.push(d.with_help(format!(
            "call `{krate}` from a test (`tests/*.wj`, `*_test.wj`), or move it under [dependencies] if the program itself needs it"
        )));
    }

    /// `use dev_crate::..` in a file that is not a test (each import once; calls through it are not reported again).
    fn dev_imports(&mut self, items: &[Item<'_>]) {
        for item in items {
            let Item::Use { path, location, .. } = item else {
                continue;
            };
            let Some(head) = path
                .first()
                .map(|h| h.split("::").next().unwrap_or(h).to_string())
            else {
                continue;
            };
            if self.refuses(&head) {
                let span = self.loc.word(location, &head);
                self.dev_dependency(&head, span, "imported here");
            }
        }
    }

    fn items(&mut self, items: &[Item<'_>]) {
        for item in items {
            match item {
                Item::Function { decl, location } => self.function(&[], decl, location),
                Item::Impl { block, location } => block
                    .functions
                    .iter()
                    .for_each(|f| self.function(&block.type_params, f, location)),
                Item::Trait { decl, .. } => {
                    self.generics.push(
                        decl.generics
                            .iter()
                            .map(|g| g.split(':').next().unwrap_or(g).trim().to_string())
                            .collect(),
                    );
                    for m in &decl.methods {
                        let Some(body) = &m.body else { continue };
                        self.generics
                            .push(m.type_params.iter().map(|p| p.name.clone()).collect());
                        self.function_enter(&m.parameters);
                        walk_block(self, body);
                        self.function_exit();
                        self.generics.pop();
                    }
                    self.generics.pop();
                }
                Item::Mod { items, .. } => {
                    let outer =
                        std::mem::replace(&mut self.imports, Imports::of(self.crates, items));
                    self.items(items);
                    self.imports = outer;
                }
                Item::Const { value, .. } | Item::Static { value, .. } => walk_expr(self, value),
                _ => {}
            }
        }
    }

    fn function(&mut self, outer: &[TypeParam], decl: &FunctionDecl<'_>, loc: &Option<Location>) {
        self.generics.push(
            outer
                .iter()
                .chain(&decl.type_params)
                .map(|p| p.name.clone())
                .collect(),
        );
        walk_function(self, decl, loc);
        self.generics.pop();
    }

    fn bind(&mut self, name: &str, t: Option<CrateTy>) {
        if let Some(scope) = self.scopes.last_mut() {
            scope.insert(name.to_string(), t);
        }
    }

    /// The innermost binding of `name`: `Some(None)` for a local that is not certainly of a crate type.
    fn local(&self, name: &str) -> Option<&Option<CrateTy>> {
        self.scopes.iter().rev().find_map(|s| s.get(name))
    }

    /// What an imported type name means: nothing when a generic parameter of the same name is in scope.
    fn imported_type(&self, name: &str) -> Option<&CrateTy> {
        if self.generics.iter().flatten().any(|g| g == name) {
            return None;
        }
        self.imports.get(name)
    }

    /// `(crate, type)` when `t` names an opaque type of a surfaced crate: `krate::T`, or `T` imported from one.
    fn crate_type(&self, t: &Type) -> Option<CrateTy> {
        match t {
            Type::Reference(inner) | Type::MutableReference(inner) => self.crate_type(inner),
            Type::Custom(n) => self.crate_type_named(n),
            _ => None,
        }
    }

    /// A type as text (a closure parameter's annotation).
    fn crate_type_text(&self, text: &str) -> Option<CrateTy> {
        let t = text.trim().trim_start_matches('&').trim_start();
        let t = t.strip_prefix("mut ").unwrap_or(t).trim();
        t.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == ':')
            .then(|| self.crate_type_named(t))?
    }

    fn crate_type_named(&self, name: &str) -> Option<CrateTy> {
        let (krate, ty) = match name.split_once("::") {
            Some((k, t)) if !t.contains("::") => (k.to_string(), t.to_string()),
            Some(_) => return None,
            None => self.imported_type(name)?.clone(),
        };
        self.crates
            .surface(&krate)?
            .types
            .contains(&ty)
            .then_some((krate, ty))
    }

    /// The crate type `e` evaluates to, when it is a surfaced call whose declared return is an opaque crate type.
    fn value_type(&self, e: &Expression<'_>) -> Option<CrateTy> {
        let (krate, key) = match e {
            Expression::Call {
                function: Expression::Identifier { name, .. },
                ..
            } => self.resolve(name)?,
            Expression::MethodCall {
                object: Expression::Identifier { name, .. },
                method,
                ..
            } => {
                let (krate, ty) = self.local(name)?.as_ref()?;
                (krate.clone(), format!("{ty}::{method}"))
            }
            _ => return None,
        };
        let s = self.crates.surface(&krate)?;
        // a surface names its own types bare (`-> Counter`)
        match s.get(&key)?.return_type.as_ref()? {
            Type::Custom(n) if s.types.contains(n) => Some((krate, n.clone())),
            _ => None,
        }
    }

    /// `written` (`f`, `krate::f`, `krate::T::m`, `T::m`) as `(crate, surface key)`; `None` when it is not a call into
    /// a Rust crate.
    fn resolve(&self, written: &str) -> Option<(String, String)> {
        let parts: Vec<&str> = written.split("::").collect();
        let declared = |krate: &str, ty: &str| {
            self.crates
                .surface(krate)
                .is_some_and(|s| s.types.iter().any(|t| t == ty))
        };
        if let [h, rest @ ..] = parts.as_slice() {
            // through the imported crate or module its functions are called by (`use vs::deep as d`, `d::low(..)`)
            if !rest.is_empty() && !self.crates.is_rust_crate(h) {
                if let Some((c, m)) = self.imports.get(h) {
                    let f = below(m, &rest.join("::"));
                    if self.is_free_fn(c, &f) {
                        return Some((c.clone(), f));
                    }
                }
            }
        }
        match parts.as_slice() {
            // a local (a closure, a function value) hides an imported function
            [name] if self.local(name).is_some() => None,
            [name] => self.imports.get(name).filter(|(_, f)| !f.is_empty()).cloned(),
            [h, f] if self.crates.is_rust_crate(h) => Some((h.to_string(), f.to_string())),
            [h, rest @ ..]
                if rest.len() > 1
                    && self.crates.is_rust_crate(h)
                    && self.is_free_fn(h, &rest.join("::")) =>
            {
                Some((h.to_string(), rest.join("::")))
            }
            [t, m] => {
                let (krate, ty) = self.imported_type(t)?;
                declared(krate, ty).then(|| (krate.clone(), format!("{ty}::{m}")))
            }
            [h, t, m] if self.crates.is_rust_crate(h) => {
                declared(h, t).then(|| (h.to_string(), format!("{t}::{m}")))
            }
            _ => None,
        }
    }

    /// Is `path` (below the crate) that of a free function, declared or not? A longer path is one when it stands in a module
    /// of the surface: `Regex::new` is a method and stays with the type checks.
    fn is_free_fn(&self, krate: &str, path: &str) -> bool {
        let Some((module, _)) = path.rsplit_once("::") else {
            return true;
        };
        let in_module = |n: &str| n.rsplit_once("::").is_some_and(|(m, _)| m == module);
        self.crates.surface(krate).is_some_and(|s| {
            s.nested.iter().any(|(n, _)| in_module(n)) || s.skipped.iter().any(|(n, _)| in_module(n))
        })
    }

    fn span(&self, loc: &Option<Location>, word: &str) -> Option<Span> {
        let loc = match (loc, self.macro_locs.last()) {
            (Some(l), Some(m)) if l.file.as_os_str().is_empty() => m.clone(),
            _ => loc.clone(),
        };
        self.loc.word(&loc, word).or_else(|| self.loc.first_use(word))
    }

    fn call(
        &mut self,
        written: &str,
        loc: &Option<Location>,
        arguments: &[(Option<String>, &Expression<'_>)],
    ) {
        let head = written.split("::").next().unwrap_or(written);
        if written.contains("::") && self.refuses(head) {
            // `probe_testing::open_fake(..)` or `probe_testing::Fake::new(..)` from a program file
            let span = self.span(loc, head);
            self.dev_dependency(head, span, "called here");
            return;
        }
        let Some((krate, key)) = self.resolve(written) else {
            return;
        };
        // a bare name or type imported from a dev-dependency: the `use` is already reported
        if self.refuses(&krate) {
            return;
        };
        let last = written.rsplit("::").next().unwrap_or(written);
        let Some(s) = self.crates.surface(&krate) else {
            let span = self.span(loc, last);
            let entry = self
                .missing
                .entry(krate)
                .or_insert_with(|| (Vec::new(), span));
            if !entry.0.contains(&key) {
                entry.0.push(key);
            }
            return;
        };
        self.check(s, &krate, &key, last, loc, arguments, false);
    }

    /// `value.method(..)` where `value` is a local of crate type `krate::ty`.
    fn method(
        &mut self,
        krate: &str,
        ty: &str,
        method: &str,
        loc: &Option<Location>,
        arguments: &[(Option<String>, &Expression<'_>)],
    ) {
        // a value of a dev-dependency type: where it came from (`use` or call) is already reported
        if self.refuses(krate) {
            return;
        }
        let Some(s) = self.crates.surface(krate) else {
            return;
        };
        self.check(
            s,
            krate,
            &format!("{ty}::{method}"),
            method,
            loc,
            arguments,
            true,
        );
    }

    /// One call of surface item `key` (`f` or `T::m`) of `krate`; `receiver` when called as `value.m(..)`.
    #[allow(clippy::too_many_arguments)]
    fn check(
        &mut self,
        s: &Surface,
        krate: &str,
        key: &str,
        last: &str,
        loc: &Option<Location>,
        arguments: &[(Option<String>, &Expression<'_>)],
        receiver: bool,
    ) {
        let path = format!("{krate}::{key}");
        let Some(decl) = s.get(key) else {
            // a `wj build` output: the function exists, the generator only cannot map its types (HashMap, ..)
            if self.crates.is_generated(krate) && s.skipped.iter().any(|(n, _)| n == key) {
                return;
            }
            let mut d = Diagnostic::error(
                "WJ0050",
                format!("function `{path}` is not declared in the signature surface of Rust crate `{krate}`"),
            );
            if let Some(sp) = self.span(loc, last) {
                d = d.at(sp.with_label("not in the surface"));
            }
            // candidates: the free functions (by their path below the crate: `deep::low`), or the methods of the same type
            let free = self.is_free_fn(krate, key);
            let (owner, names, name): (Option<&str>, Vec<&str>, &str) =
                match key.split_once("::").filter(|_| !free) {
                    Some((ty, _)) => (
                        Some(ty),
                        s.methods
                            .iter()
                            .filter(|(t, _)| t == ty)
                            .map(|(_, f)| f.name.as_str())
                            .collect(),
                        last,
                    ),
                    None => (None, s.free_fns().map(|(path, _)| path).collect(), key),
                };
            let best = names
                .into_iter()
                .map(|n| (crate::fuzzy_matcher::levenshtein_distance(name, n), n))
                .filter(|(dist, _)| *dist <= (name.len() / 3).clamp(1, 3))
                .min();
            let prefix = owner.map(|t| format!("{t}::")).unwrap_or_default();
            // a function of a module is declared in its `pub mod` block
            let in_module = key.rsplit_once("::").filter(|_| owner.is_none()).map(|(module, f)| {
                format!("pub mod {} {{ pub fn {f}(..) }}", module.replace("::", " { pub mod "))
                    + &" }".repeat(module.matches("::").count())
            });
            d = match (s.skipped.iter().find(|(n, _)| n == key), best, owner) {
                (Some((_, why)), _, _) => {
                    let declaration = in_module.unwrap_or_else(|| format!("pub fn {key}(..)"));
                    d.with_help(format!(
                        "the generator skipped it ({why}); to declare it by hand run `wj rust-surface {krate} --write` and add `{declaration}` to rust/{krate}.wji"
                    ))
                }
                (None, Some((_, n)), _) => d.with_help(format!("a function with a similar name is declared: `{krate}::{prefix}{n}`")),
                (None, None, Some(ty)) => d.with_help(format!("declare it in `impl {ty}` in {} (`pub fn {last}(..) -> ..`)", s.path.display())),
                (None, None, None) => {
                    let declaration = in_module.unwrap_or_else(|| format!("pub fn {last}(..) -> .."));
                    d.with_help(format!("declare it in {} (`{declaration}`)", s.path.display()))
                }
            };
            self.out.push(d);
            return;
        };
        if receiver && !decl.parameters.first().is_some_and(|p| p.name == "self") {
            let ty = key.split_once("::").map_or(key, |(t, _)| t);
            let mut d = Diagnostic::error("WJ0050", format!("`{path}` has no `self` receiver: it is an associated function of `{krate}::{ty}`"));
            if let Some(sp) = self.span(loc, last) {
                d = d.at(sp.with_label("called on a value"));
            }
            self.out.push(d.with_help(format!(
                "call it as `{ty}::{last}(..)` (declared in {})",
                s.path.display()
            )));
            return;
        }
        // on a value the receiver is the value; by path it is the first argument (`T::bump(c, 1)`)
        let params: Vec<_> = decl
            .parameters
            .iter()
            .filter(|p| !(receiver && p.name == "self"))
            .collect();
        if params.len() != arguments.len() {
            let n = params.len();
            let mut d = Diagnostic::error(
                "WJ0013",
                format!(
                    "function `{path}` takes {n} argument{} but {} {} supplied",
                    if n == 1 { "" } else { "s" },
                    arguments.len(),
                    if arguments.len() == 1 { "was" } else { "were" }
                ),
            );
            if let Some(sp) = self.span(loc, last) {
                d = d.at(sp.with_label(format!("expected {n} argument(s)")));
            }
            self.out.push(d.with_help(format!("declared in {}", s.path.display())));
            return;
        }
        for ((_, arg), p) in arguments.iter().zip(params) {
            if p.name == "self" {
                continue;
            }
            if let Expression::Literal { value, location } = arg {
                let span = self.loc.literal(location, value);
                if let Some(d) = check_literal(value, &p.type_, self.idx, span, &format!(" in argument of `{path}`")) {
                    self.out.push(d);
                }
            }
        }
    }
}

impl Visitor for Calls<'_, '_> {
    fn stmt(&mut self, st: &Statement<'_>) {
        let Statement::Let {
            pattern,
            type_,
            value,
            ..
        } = st
        else {
            return;
        };
        if !matches!(pattern, Pattern::Identifier(_) | Pattern::MutBinding(_)) {
            return;
        }
        // typed now, bound when the pattern is reached: after the value, which still sees the outer binding
        let t = match type_ {
            Some(t) => self.crate_type(t),
            None => self.value_type(value),
        };
        if let Some(t) = t {
            self.pending.insert(addr(pattern), t);
        }
    }

    fn pattern(&mut self, p: &Pattern<'_>) {
        let name = match p {
            Pattern::Identifier(n)
            | Pattern::Ref(n)
            | Pattern::RefMut(n)
            | Pattern::MutBinding(n) => n,
            Pattern::EnumVariant(_, EnumPatternBinding::Single(n)) => n,
            _ => return,
        };
        let t = self.pending.remove(&addr(p));
        self.bind(name, t);
    }

    /// `c`, `c: krate::T`, `(a, b)`, `_` (the parser keeps closure parameters as text).
    fn closure(&mut self, params: &[String]) {
        for p in params {
            let (pat, ty) = match p.split_once(':') {
                Some((pat, ty)) => (pat.trim(), self.crate_type_text(ty)),
                None => (p.trim(), None),
            };
            match pat.strip_prefix('(').and_then(|s| s.strip_suffix(')')) {
                Some(parts) => parts
                    .split(',')
                    .map(str::trim)
                    .filter(|n| !n.is_empty() && *n != "_")
                    .for_each(|n| self.bind(n, None)),
                None if pat != "_" => self.bind(pat, ty),
                None => {}
            }
        }
    }

    fn function_enter(&mut self, params: &[Parameter<'_>]) {
        self.scopes.push(HashMap::new());
        for p in params {
            let t = self.crate_type(&p.type_);
            match (&p.pattern, t) {
                (None, t) => self.bind(&p.name, t),
                (Some(pat), Some(t)) => {
                    self.pending.insert(addr(pat), t);
                }
                (Some(_), None) => {}
            }
        }
    }

    fn function_exit(&mut self) {
        self.scopes.pop();
    }

    fn block_enter(&mut self, _stmts: &[&Statement<'_>]) {
        self.scopes.push(HashMap::new());
    }

    fn block_exit(&mut self) {
        self.scopes.pop();
    }

    fn bindings_enter(&mut self) {
        self.scopes.push(HashMap::new());
    }

    fn bindings_exit(&mut self) {
        self.scopes.pop();
    }

    fn expr(&mut self, e: &Expression<'_>) {
        match e {
            Expression::Call {
                function: Expression::Identifier { name, location },
                arguments,
                ..
            } => {
                let (name, location) = (name.clone(), location.clone());
                self.call(&name, &location, arguments);
            }
            Expression::MethodCall {
                object: Expression::Identifier { name, .. },
                method,
                arguments,
                location,
                ..
            } => {
                if let Some(Some((krate, ty))) = self.local(name).cloned() {
                    self.method(&krate, &ty, method, location, arguments);
                }
            }
            _ => {}
        }
    }

    fn macro_enter(&mut self, e: &Expression<'_>) {
        self.macro_locs.push(e.location());
    }

    fn macro_exit(&mut self) {
        self.macro_locs.pop();
    }
}
