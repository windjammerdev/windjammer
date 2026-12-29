//! WJ0015 for a std method ADR-0039 removed (`s.substring(a, b)`, `o.map_or(d, f)`), with what to write instead.
//!
//! Decided from declarations: the receiver has the type its declaration gives it (`types.rs`), `std/rust_core.wji`
//! declares no such method on that type, and `docs/std_surface.toml` lists it as removed
//! (`stdlib_surface::removed_methods`). A receiver whose type no declaration gives is judged only when the name can be
//! nothing else: no type of the program, of its Windjammer dependencies or of std has a method of that name, and the
//! program holds no value of a type this check cannot see (a Rust crate's, an `extern` one).
//!
//! One walk serves `wj check`, `wj run` and the gate that stops `wj build` (the walk of WJ0051), so every target
//! refuses the same calls.

use super::facts::Facts;
use super::types::{strip_refs, user_type};
use crate::check::front::Parsed;
use crate::check::locate::Locator;
use crate::diagnostics::{Applicability, Diagnostic, Edit, Fix, SourceIndex};
use crate::parser::ast::core::Item;
use crate::parser::{SourceLocation, Type};
use crate::stdlib_surface::removed_methods::{RemovedMethod, RemovedMethods};
use crate::typing::core_surface::{
    is_element_container, is_map_container, surface_type_name, ITERATOR,
};
use std::path::Path;

pub const CODE: &str = "WJ0015";

/// What the walk knows of the receiver of a call.
#[derive(Debug, Clone, PartialEq)]
pub enum Receiver {
    Typed(Type),
    /// A name that is no local: a constant, or a module or type (then the call is not a method call).
    Named(String),
    Unknown,
}

/// A method call whose name is removed from some std type.
#[derive(Debug, Clone)]
pub struct Call {
    pub receiver: Receiver,
    pub method: String,
    pub at: SourceLocation,
}

/// Whether the check has a question about a call of `method` on `receiver`: cheap, and no for every call of a
/// declared method. The rows are read only for the others.
pub fn asks(facts: &Facts, receiver: &Receiver, method: &str) -> bool {
    match receiver {
        Receiver::Typed(t) => {
            row_for(facts, t, method).is_some()
                || (is_open(facts, t) && row_by_name(facts, method).is_some())
        }
        Receiver::Named(_) | Receiver::Unknown => row_by_name(facts, method).is_some(),
    }
}

/// The surface type of a value of type `t`.
fn surface_of(t: &Type) -> Option<&'static str> {
    match strip_refs(t) {
        Type::Custom(n) if n == "char" => Some("Char"),
        t => surface_type_name(t),
    }
}

/// The type says nothing yet (`_`, a type parameter).
fn is_open(facts: &Facts, t: &Type) -> bool {
    matches!(strip_refs(t), Type::Infer | Type::Generic(_)) && user_type(facts, t).is_none()
}

fn rows(facts: &Facts) -> &RemovedMethods {
    facts.removed.get_or_init(RemovedMethods::load)
}

/// The row of `method` for a receiver of type `t`, when the surface does not declare the method for it.
fn row_for<'f>(facts: &'f Facts, t: &Type, method: &str) -> Option<&'f RemovedMethod> {
    if user_type(facts, t).is_some() {
        return None;
    }
    let on = surface_of(t)?;
    if facts.core?.declared(on, method).is_some() {
        return None;
    }
    let as_iterator = || {
        (is_element_container(on) || is_map_container(on))
            .then(|| rows(facts).on_type(ITERATOR, method))
            .flatten()
    };
    rows(facts).on_type(on, method).or_else(as_iterator)
}

/// The row of a name that no std type has any more.
fn row_by_name<'f>(facts: &'f Facts, method: &str) -> Option<&'f RemovedMethod> {
    if crate::stdlib_surface::known_methods::is_surface_method(method) {
        return None;
    }
    rows(facts).named(method)
}

/// The methods the program adds to types it does not declare, and every method it declares.
struct Declares<'m> {
    method: &'m str,
    /// Types declared here; an `impl` of any other type extends it.
    own: Vec<String>,
    on_own_type: bool,
    extends: bool,
}

impl Declares<'_> {
    fn types(&mut self, items: &[Item<'_>]) {
        for i in items {
            match i {
                Item::Struct { decl, .. } => self.own.push(decl.name.clone()),
                Item::Enum { decl, .. } => self.own.push(decl.name.clone()),
                Item::Mod { items, .. } => self.types(items),
                _ => {}
            }
        }
    }

    fn methods(&mut self, items: &[Item<'_>]) {
        for i in items {
            match i {
                Item::Impl { block, .. }
                    if block.functions.iter().any(|f| f.name == self.method) =>
                {
                    let ty = block.type_name.split('<').next().unwrap_or_default().trim();
                    if self.own.iter().any(|t| t == ty) {
                        self.on_own_type = true;
                    } else {
                        self.extends = true;
                    }
                }
                Item::Trait { decl, .. } => {
                    self.extends |= decl.methods.iter().any(|m| m.name == self.method)
                }
                // a field that holds a function is called like a method
                Item::Struct { decl, .. } => {
                    self.on_own_type |= decl.fields.iter().any(|f| f.name == self.method)
                }
                Item::Mod { items, .. } => self.methods(items),
                _ => {}
            }
        }
    }
}

/// What the whole program says about a name, asked only for a call the walk has a question about.
struct Program<'p> {
    parsed: &'p [&'p Parsed],
    dependencies: Vec<crate::check::dep_sources::DepSource>,
    /// The program can hold a value of a type no source here declares.
    unseen_types: bool,
}

impl<'p> Program<'p> {
    fn load(parsed: &'p [&'p Parsed], root: Option<&Path>) -> Self {
        let dir = root
            .and_then(crate::check::effects::manifest_path)
            .and_then(|m| m.parent().map(Path::to_path_buf));
        let dependencies = dir
            .as_deref()
            .map(crate::check::dep_sources::load)
            .unwrap_or_default();
        let declared = dir
            .as_deref()
            .map(crate::module_system::project::dependency_crate_names)
            .unwrap_or_default();
        let read = |name: &str| dependencies.iter().any(|d| d.name == name && d.complete);
        let own_lib = dir
            .as_deref()
            .and_then(crate::module_system::project::own_lib_name);
        let modules: Vec<String> = parsed
            .iter()
            .flat_map(|p| {
                Path::new(&p.file)
                    .components()
                    .map(|c| {
                        c.as_os_str()
                            .to_string_lossy()
                            .trim_end_matches(".wj")
                            .to_string()
                    })
                    .collect::<Vec<_>>()
            })
            .collect();
        let outside = |first: &str| {
            !(first.starts_with("std")
                || first.starts_with('.')
                || matches!(first, "crate" | "self" | "super"))
                && !read(first)
                && own_lib.as_deref() != Some(first)
                && !modules.iter().any(|m| m == first)
        };
        let unseen_types = declared.iter().any(|d| !read(d))
            || parsed
                .iter()
                .any(|p| reaches_outside(&p.program.items, &outside));
        Program {
            parsed,
            dependencies,
            unseen_types,
        }
    }

    fn declares<'m>(&self, method: &'m str) -> Declares<'m> {
        let mut d = Declares {
            method,
            own: Vec::new(),
            on_own_type: false,
            extends: false,
        };
        let own = self.parsed.iter().map(|p| &p.program.items);
        let all: Vec<_> = own
            .chain(
                self.dependencies
                    .iter()
                    .flat_map(|d| &d.files)
                    .map(|f| &f.program.items),
            )
            .collect();
        all.iter().for_each(|items| d.types(items));
        all.iter().for_each(|items| d.methods(items));
        d
    }

    /// The declared type of the program's constant `name`.
    fn constant(&self, name: &str) -> Option<&Type> {
        fn find<'t>(items: &'t [Item<'_>], wanted: &str) -> Option<&'t Type> {
            items.iter().find_map(|i| match i {
                Item::Const { name, type_, .. } | Item::Static { name, type_, .. }
                    if name == wanted =>
                {
                    Some(type_)
                }
                Item::Mod { items, .. } => find(items, wanted),
                _ => None,
            })
        }
        self.parsed
            .iter()
            .find_map(|p| find(&p.program.items, name))
    }
}

/// An import of something `outside` says is neither std, the program nor a dependency read here, or an `extern` item.
fn reaches_outside(items: &[Item<'_>], outside: &dyn Fn(&str) -> bool) -> bool {
    items.iter().any(|i| match i {
        Item::Use { path, .. } => path
            .first()
            .is_some_and(|f| outside(f.split("::").next().unwrap_or(f))),
        Item::Function { decl, .. } => decl.is_extern,
        Item::Impl { block, .. } => block.is_extern,
        Item::Mod { items, .. } => reaches_outside(items, outside),
        _ => false,
    })
}

/// The diagnostics of the calls the walk of each file recorded.
pub fn report(
    parsed: &[&Parsed],
    facts: &Facts,
    calls: &[(usize, Vec<Call>)],
    root: Option<&Path>,
    out: &mut Vec<Diagnostic>,
) {
    if calls.iter().all(|(_, c)| c.is_empty()) {
        return;
    }
    let program = Program::load(parsed, root);
    for (file, calls) in calls {
        let p = parsed[*file];
        let ix = SourceIndex::new(p.file.clone(), &p.text);
        let loc = Locator::new(&ix);
        for c in calls {
            let known = match &c.receiver {
                Receiver::Typed(t) => Some(t),
                Receiver::Named(n) => match program.constant(n) {
                    Some(t) => Some(t),
                    None => continue,
                },
                Receiver::Unknown => None,
            };
            let declares = program.declares(&c.method);
            let row = match known {
                Some(t) if !is_open(facts, t) => {
                    row_for(facts, t, &c.method).filter(|_| !declares.extends)
                }
                _ => row_by_name(facts, &c.method).filter(|_| {
                    !program.unseen_types && !declares.extends && !declares.on_own_type
                }),
            };
            if let Some(d) = row.and_then(|row| diagnostic(row, &loc, &c.at)) {
                out.push(d);
            }
        }
    }
}

/// The diagnostic for a call of `row`'s method at `at`.
pub fn diagnostic(
    row: &RemovedMethod,
    loc: &Locator<'_>,
    at: &SourceLocation,
) -> Option<Diagnostic> {
    let name = loc
        .word(at, &row.name)
        .or_else(|| loc.first_use(&row.name))?;
    let mut d = Diagnostic::error(CODE, row.message())
        .at(name.clone().with_label("removed method"))
        .with_help(row.help());
    if let Some((start, end, args)) = call_text(loc.ix.text(), name.byte_start, name.byte_end) {
        if let Some(text) = row.rewrite(&args) {
            d = d.with_fix(Fix {
                description: format!("write `{text}`"),
                applicability: Applicability::MachineApplicable,
                edits: vec![Edit {
                    span: loc.ix.span(start, end),
                    replacement: text,
                }],
            });
        }
    }
    Some(d)
}

/// The text of the call whose method name is at `start..end`: from its `.` to its `)`, and its arguments. `None` when
/// the name is not written as `.name(..)`, or an argument would change its meaning in another place (a comment, a line
/// break inside it, an operator that binds more loosely than a range).
fn call_text(text: &str, start: usize, end: usize) -> Option<(usize, usize, Vec<&str>)> {
    let dot = text[..start].strip_suffix('.')?.len();
    let open = end + text[end..].strip_prefix('(').map(|_| 0)?;
    let masked = crate::check::locate::masked_ranges(&text[open..]);
    let code = |i: usize| !masked.iter().any(|&(s, e)| i >= s && i < e);
    let (mut depth, mut from, mut args) = (0usize, 1usize, Vec::new());
    let body = &text[open..];
    for (i, b) in body.bytes().enumerate().filter(|(i, _)| code(*i)) {
        match b {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => {
                depth -= 1;
                if depth == 0 {
                    if !body[from..i].trim().is_empty() {
                        args.push(body[from..i].trim());
                    }
                    let plain = |a: &&str| {
                        !["..", "??", "\n", "//", "/*", "if ", "match "]
                            .iter()
                            .any(|t| a.contains(t))
                    };
                    let one = args.len() == 1;
                    return (one || args.iter().all(plain)).then_some((dot, open + i + 1, args));
                }
            }
            b',' if depth == 1 => {
                args.push(body[from..i].trim());
                from = i + 1;
            }
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(text: &str) -> Option<(&str, Vec<&str>)> {
        let at = text.find("gone")?;
        call_text(text, at, at + 4).map(|(s, e, a)| (&text[s..e], a))
    }

    #[test]
    fn a_call_is_its_dot_to_its_parenthesis() {
        assert_eq!(
            call("x = s.gone(1, f(a, b)) + 1"),
            Some((".gone(1, f(a, b))", vec!["1", "f(a, b)"]))
        );
        assert_eq!(call("s.gone()[0]"), Some((".gone()", vec![])));
        assert_eq!(
            call("s.gone(1,\n    2)"),
            Some((".gone(1,\n    2)", vec!["1", "2"]))
        );
        assert_eq!(
            call("s.gone(\")\", 'x')"),
            Some((".gone(\")\", 'x')", vec!["\")\"", "'x'"]))
        );
        assert_eq!(
            call("s.gone(|a, b| a)"),
            Some((".gone(|a, b| a)", vec!["|a", "b| a"])),
            "a closure's own comma splits too"
        );
    }

    #[test]
    fn a_call_that_cannot_be_rewritten_in_place_has_no_text() {
        assert_eq!(call("gone(1)"), None, "not a method call");
        assert_eq!(call("s.gone"), None);
        assert_eq!(
            call("s.gone(a ?? 0, b)"),
            None,
            "`??` binds more loosely than a range"
        );
        assert_eq!(
            call("s.gone(1, f(\n    2))"),
            None,
            "an argument over two lines"
        );
        assert_eq!(
            call("s.gone(1, 2 // why\n)"),
            None,
            "a comment would be lost"
        );
    }
}
