//! Calls into Rust crates checked against their signature surfaces (ADR-0026).
//!
//! For a crate with `rust/<crate>.wji`: `WJ0050` for a function the surface does not declare (and for a
//! malformed surface), `WJ0013` for a wrong argument count, `WJ0003` for a literal of the wrong kind. Calls are
//! `crate::f(..)` or `f(..)` brought in by `use crate::f` / `use crate::*`. Methods of opaque crate types (ADR-0031)
//! are checked the same way when called by path (`crate::T::m(..)`, or `T::m(..)` after `use crate::T`) or on a
//! value whose crate type is certain: a parameter, an annotated `let`, or a `let` bound to a surfaced call, when
//! the name is bound once in the function (anything less certain is left unchecked). A call into a crate with no
//! surface at all (hand-written or generated into `.wj-cache`) is `W0014` with the exact `wj rust-surface`
//! command; the effect pass still attributes it (`ir::effect_facts`). Stale generated surfaces: `rust_surface_health`.

use super::front::Parsed;
use super::locate::Locator;
use super::semantic::{check_literal, walk_block, walk_expr, Index, Visitor};
use crate::diagnostics::{Diagnostic, SourceIndex, Span};
use crate::package::rust_surface::{RustCrates, Surface};
use crate::parser::ast::core::{Expression, FunctionDecl, Item, Pattern, Statement};
use crate::parser::Type;
use crate::source_map::Location;
use std::collections::{BTreeMap, HashMap};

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
        let imports = imports(crates, &p.program.items);
        let six = SourceIndex::new(p.file.clone(), &p.text);
        let mut v = Calls { crates, idx, imports, loc: Locator::new(&six), macro_locs: Vec::new(), missing: &mut missing, out: &mut *out, locals: HashMap::new(), binds: HashMap::new() };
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

/// Bare names imported from surfaced crates: `use strsim::levenshtein` (alias honored) and `use strsim::*`.
fn imports(crates: &RustCrates, items: &[Item<'_>]) -> HashMap<String, (String, String)> {
    let mut out = HashMap::new();
    for item in items {
        let Item::Use { path, alias, .. } = item else { continue };
        let (Some(head), Some(last)) = (path.first(), path.last()) else { continue };
        let Some(s) = crates.surface(head) else {
            if crates.is_rust_crate(head) && path.len() == 2 && last != "*" {
                out.insert(alias.clone().unwrap_or_else(|| last.clone()), (head.clone(), last.clone()));
            }
            continue;
        };
        if path.len() == 2 && last == "*" {
            for f in &s.fns {
                out.insert(f.name.clone(), (head.clone(), f.name.clone()));
            }
            for t in &s.types {
                out.insert(t.clone(), (head.clone(), t.clone()));
            }
        } else if path.len() == 2 {
            out.insert(alias.clone().unwrap_or_else(|| last.clone()), (head.clone(), last.clone()));
        }
    }
    out
}

struct Calls<'a, 'o> {
    crates: &'a RustCrates,
    idx: &'a Index,
    imports: HashMap<String, (String, String)>,
    loc: Locator<'a>,
    macro_locs: Vec<Option<Location>>,
    missing: &'o mut Missing,
    out: &'o mut Vec<Diagnostic>,
    /// Locals of the function being walked whose crate type is certain: name -> `(crate, type)`.
    locals: HashMap<String, (String, String)>,
    /// How many times each name is bound in the function being walked (parameters, patterns, closure parameters).
    binds: HashMap<String, usize>,
}

impl Calls<'_, '_> {
    fn items(&mut self, items: &[Item<'_>]) {
        for item in items {
            match item {
                Item::Function { decl, .. } => self.function(decl),
                Item::Impl { block, .. } => block.functions.iter().for_each(|f| self.function(f)),
                Item::Trait { decl, .. } => {
                    // no crate-typed locals in default trait bodies: receiver calls there stay unchecked
                    self.locals.clear();
                    self.binds.clear();
                    decl.methods.iter().filter_map(|m| m.body.as_ref()).for_each(|b| walk_block(self, b))
                }
                Item::Mod { items, .. } => self.items(items),
                Item::Const { value, .. } | Item::Static { value, .. } => walk_expr(self, value),
                _ => {}
            }
        }
    }

    fn function(&mut self, decl: &FunctionDecl<'_>) {
        let mut b = Binds::default();
        decl.parameters.iter().for_each(|p| b.add(&p.name));
        walk_block(&mut b, &decl.body);
        self.binds = b.0;
        self.locals.clear();
        for p in &decl.parameters {
            if let Some(t) = self.crate_type(&p.type_) {
                self.bind(&p.name, t);
            }
        }
        walk_block(self, &decl.body);
        self.locals.clear();
    }

    /// Record `name: (crate, type)` when the name is bound exactly once in the function.
    fn bind(&mut self, name: &str, t: (String, String)) {
        if self.binds.get(name) == Some(&1) {
            self.locals.insert(name.to_string(), t);
        }
    }

    /// `(crate, type)` when `t` names an opaque type of a surfaced crate: `krate::T`, or `T` imported from one.
    fn crate_type(&self, t: &Type) -> Option<(String, String)> {
        let name = match t {
            Type::Reference(inner) | Type::MutableReference(inner) => return self.crate_type(inner),
            Type::Custom(n) => n,
            _ => return None,
        };
        let (krate, ty) = match name.split_once("::") {
            Some((k, t)) if !t.contains("::") => (k.to_string(), t.to_string()),
            Some(_) => return None,
            None => self.imports.get(name.as_str())?.clone(),
        };
        self.crates.surface(&krate)?.types.contains(&ty).then_some((krate, ty))
    }

    /// The crate type `e` evaluates to, when it is a surfaced call whose declared return is an opaque crate type.
    fn value_type(&self, e: &Expression<'_>) -> Option<(String, String)> {
        let (krate, key) = match e {
            Expression::Call { function: Expression::Identifier { name, .. }, .. } => self.resolve(name)?,
            Expression::MethodCall { object: Expression::Identifier { name, .. }, method, .. } => {
                let (krate, ty) = self.locals.get(name)?;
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
        let declared = |krate: &str, ty: &str| self.crates.surface(krate).is_some_and(|s| s.types.iter().any(|t| t == ty));
        match parts.as_slice() {
            [name] => self.imports.get(*name).cloned(),
            [h, f] if self.crates.is_rust_crate(h) => Some((h.to_string(), f.to_string())),
            [t, m] => {
                let (krate, ty) = self.imports.get(*t)?;
                declared(krate, ty).then(|| (krate.clone(), format!("{ty}::{m}")))
            }
            [h, t, m] if self.crates.is_rust_crate(h) => declared(h, t).then(|| (h.to_string(), format!("{t}::{m}"))),
            _ => None,
        }
    }

    fn span(&self, loc: &Option<Location>, word: &str) -> Option<Span> {
        let loc = match (loc, self.macro_locs.last()) {
            (Some(l), Some(m)) if l.file.as_os_str().is_empty() => m.clone(),
            _ => loc.clone(),
        };
        self.loc.word(&loc, word).or_else(|| self.loc.first_use(word))
    }

    fn call(&mut self, written: &str, loc: &Option<Location>, arguments: &[(Option<String>, &Expression<'_>)]) {
        let Some((krate, key)) = self.resolve(written) else { return };
        let last = written.rsplit("::").next().unwrap_or(written);
        let Some(s) = self.crates.surface(&krate) else {
            let span = self.span(loc, last);
            let entry = self.missing.entry(krate).or_insert_with(|| (Vec::new(), span));
            if !entry.0.contains(&key) {
                entry.0.push(key);
            }
            return;
        };
        self.check(s, &krate, &key, last, loc, arguments, false);
    }

    /// `value.method(..)` where `value` is a local of crate type `krate::ty`.
    fn method(&mut self, krate: &str, ty: &str, method: &str, loc: &Option<Location>, arguments: &[(Option<String>, &Expression<'_>)]) {
        let Some(s) = self.crates.surface(krate) else { return };
        self.check(s, krate, &format!("{ty}::{method}"), method, loc, arguments, true);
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
            // candidates: the free functions, or the methods of the same type
            let (owner, names): (Option<&str>, Vec<&str>) = match key.split_once("::") {
                Some((ty, _)) => (Some(ty), s.methods.iter().filter(|(t, _)| t == ty).map(|(_, f)| f.name.as_str()).collect()),
                None => (None, s.fns.iter().map(|f| f.name.as_str()).collect()),
            };
            let best = names
                .into_iter()
                .map(|n| (crate::fuzzy_matcher::levenshtein_distance(last, n), n))
                .filter(|(dist, _)| *dist <= (last.len() / 3).clamp(1, 3))
                .min();
            let prefix = owner.map(|t| format!("{t}::")).unwrap_or_default();
            d = match (s.skipped.iter().find(|(n, _)| n == key), best, owner) {
                (Some((_, why)), _, _) => d.with_help(format!(
                    "the generator skipped it ({why}); to declare it by hand run `wj rust-surface {krate} --write` and add `pub fn {key}(..)` to rust/{krate}.wji"
                )),
                (None, Some((_, n)), _) => d.with_help(format!("a function with a similar name is declared: `{krate}::{prefix}{n}`")),
                (None, None, Some(ty)) => d.with_help(format!("declare it in `impl {ty}` in {} (`pub fn {last}(..) -> ..`)", s.path.display())),
                (None, None, None) => d.with_help(format!("declare it in {} (`pub fn {last}(..) -> ..`)", s.path.display())),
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
            self.out.push(d.with_help(format!("call it as `{ty}::{last}(..)` (declared in {})", s.path.display())));
            return;
        }
        // on a value the receiver is the value; by path it is the first argument (`T::bump(c, 1)`)
        let params: Vec<_> = decl.parameters.iter().filter(|p| !(receiver && p.name == "self")).collect();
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

/// How many times each name is bound in a function body (`let`, `for` and `match` patterns, closure parameters).
#[derive(Default)]
struct Binds(HashMap<String, usize>);

impl Binds {
    fn add(&mut self, name: &str) {
        *self.0.entry(name.to_string()).or_default() += 1;
    }
}

impl Visitor for Binds {
    fn pattern(&mut self, p: &Pattern<'_>) {
        if let Pattern::Identifier(n) | Pattern::Ref(n) | Pattern::RefMut(n) | Pattern::MutBinding(n) = p {
            self.add(n);
        }
    }

    fn closure(&mut self, params: &[String]) {
        params.iter().for_each(|n| self.add(n));
    }
}

impl Visitor for Calls<'_, '_> {
    fn stmt(&mut self, st: &Statement<'_>) {
        let Statement::Let { pattern: Pattern::Identifier(name) | Pattern::MutBinding(name), type_, value, .. } = st else { return };
        let t = match type_ {
            Some(t) => self.crate_type(t),
            None => self.value_type(value),
        };
        if let Some(t) = t {
            self.bind(name, t);
        }
    }

    fn expr(&mut self, e: &Expression<'_>) {
        match e {
            Expression::Call { function: Expression::Identifier { name, location }, arguments, .. } => {
                let (name, location) = (name.clone(), location.clone());
                self.call(&name, &location, arguments);
            }
            Expression::MethodCall { object: Expression::Identifier { name, .. }, method, arguments, location, .. } => {
                if let Some((krate, ty)) = self.locals.get(name).cloned() {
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
