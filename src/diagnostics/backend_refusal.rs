//! What a backend refusal means once the front end has accepted the program (ADR-0042 section 3).
//!
//! The front end is the judge of a program. When it accepts one and the Rust generated from it does not compile, the
//! compiler is at fault: it missed a mistake or generated wrong code. Such an error is `WJ0099`, and the translation of
//! the backend's own error is kept as a description of it. Some calls are judged by the backend on purpose, because the
//! front end has nothing to judge them by ([`Unjudged`]). An error at one of those keeps its translation.

use super::model::{Backend, Category, Diagnostic, Origin};
use crate::error_mapper::RustcSpan;
use crate::source_map::OpenCall;
use std::collections::HashMap;
use std::path::Path;
use syn::spanned::Spanned;
use syn::visit::{self, Visit};

/// What the front end leaves to the backend, for want of a type or a declaration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unjudged {
    /// A method call on a value whose type the compiler does not know.
    UnknownType {
        method: String,
        wj_line: Option<usize>,
    },
    /// An item of a Rust library that no declaration of the program describes.
    Undeclared { library: String, item: String },
}

impl Unjudged {
    fn reason(&self) -> String {
        match self {
            Unjudged::UnknownType { method, wj_line } => {
                let line = wj_line.map(|l| format!(" (line {l})")).unwrap_or_default();
                format!(
                    "`wj check` does not know the type of the value `{method}` is called on{line}"
                )
            }
            Unjudged::Undeclared { library, item } => {
                format!("`wj check` has no declaration of `{item}` from the library `{library}`")
            }
        }
    }

    fn remedy(&self) -> String {
        match self {
            Unjudged::UnknownType { .. } => {
                "a declared type (`let value: T = ..`) lets the check judge it".to_string()
            }
            Unjudged::Undeclared { library, .. } => format!(
                "a declaration in `rust/{library}.wji` lets the check judge it (`wj rust-surface {library} --write` starts the file)"
            ),
        }
    }
}

/// Where an error lies with respect to what the front end does not judge.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Place {
    /// The error is about this.
    pub at: Option<Unjudged>,
    /// The method calls of the function the error is in that the front end does not judge.
    pub in_function: Vec<Unjudged>,
}

/// Is an item (`f`, `Type`, `Type::method`) of a library without a declaration? Arguments: the library, the item.
pub type IsUndeclared<'a> = &'a dyn Fn(&str, &str) -> bool;

/// The [`Place`] of an error the backend located at `spans` of the generated file `rust`, whose open calls are `open`.
pub fn place(
    rust: &str,
    spans: &[RustcSpan],
    open: &[OpenCall],
    undeclared: IsUndeclared,
) -> Place {
    let Ok(file) = syn::parse_file(rust) else {
        return Place::default();
    };
    let mut imports = HashMap::new();
    for item in &file.items {
        if let syn::Item::Use(u) = item {
            imported(&u.tree, &mut Vec::new(), &mut imports);
        }
    }
    let mut finder = Finder {
        spans: spans.iter().map(Extent::of_backend).collect(),
        primary: spans.iter().find(|s| s.is_primary).map(Extent::of_backend),
        open,
        undeclared,
        imports,
        in_type: None,
        function: None,
        found: Place::default(),
    };
    finder.visit_file(&file);
    finder.found
}

/// The names a `use` tree brings in, each with the path it stands for.
fn imported(tree: &syn::UseTree, path: &mut Vec<String>, out: &mut HashMap<String, Vec<String>>) {
    let full = |last: &syn::Ident| path.iter().cloned().chain([plain(last)]).collect();
    match tree {
        syn::UseTree::Path(p) => {
            path.push(plain(&p.ident));
            imported(&p.tree, path, out);
            path.pop();
        }
        syn::UseTree::Name(n) => {
            out.insert(plain(&n.ident), full(&n.ident));
        }
        syn::UseTree::Rename(r) => {
            out.insert(plain(&r.rename), full(&r.ident));
        }
        syn::UseTree::Group(g) => g.items.iter().for_each(|t| imported(t, path, out)),
        syn::UseTree::Glob(_) => {}
    }
}

/// A range of a file, as 1-based lines and 0-based columns.
#[derive(Debug, Clone, Copy)]
struct Extent {
    from: (usize, usize),
    to: (usize, usize),
}

impl Extent {
    fn of_backend(s: &RustcSpan) -> Self {
        Extent {
            from: (s.line_start, s.column_start.saturating_sub(1)),
            to: (s.line_end, s.column_end.saturating_sub(1)),
        }
    }

    fn of_node(node: &impl Spanned) -> Self {
        let span = node.span();
        let (from, to) = (span.start(), span.end());
        Extent {
            from: (from.line, from.column),
            to: (to.line, to.column),
        }
    }

    fn covers(&self, inner: &Extent) -> bool {
        self.from <= inner.from && inner.to <= self.to
    }
}

struct Finder<'a> {
    spans: Vec<Extent>,
    primary: Option<Extent>,
    open: &'a [OpenCall],
    undeclared: IsUndeclared<'a>,
    imports: HashMap<String, Vec<String>>,
    in_type: Option<String>,
    function: Option<String>,
    found: Place,
}

impl Finder<'_> {
    /// The unjudged calls of the current function, of `method` if one is named.
    fn unjudged_here(&self, method: Option<&str>) -> Vec<Unjudged> {
        let here = self
            .open
            .iter()
            .filter(|c| Some(&c.function) == self.function.as_ref() && c.in_type == self.in_type);
        here.filter(|c| method.is_none_or(|m| c.method == m))
            .filter_map(|c| match &c.on_type {
                None => Some(Unjudged::UnknownType {
                    method: c.method.clone(),
                    wj_line: c.wj_line,
                }),
                Some(ty) => self.undeclared_item(&[ty.clone(), c.method.clone()]),
            })
            .collect()
    }

    /// The undeclared library item a path of the generated file names, its first name looked up in the imports.
    fn undeclared_item(&self, path: &[String]) -> Option<Unjudged> {
        let (first, rest) = path.split_first()?;
        let mut full = self
            .imports
            .get(first)
            .cloned()
            .unwrap_or_else(|| vec![first.clone()]);
        full.extend(rest.iter().cloned());
        let (library, item) = full.split_first()?;
        let item = item.join("::");
        (!item.is_empty() && (self.undeclared)(library, &item)).then(|| Unjudged::Undeclared {
            library: library.clone(),
            item,
        })
    }

    /// Is the error about the call `whole` of the thing at `name`: the name, the call or its result? An error about a
    /// larger expression that merely holds the call is not about it.
    fn is_about(&self, whole: Extent, name: Extent) -> bool {
        self.spans
            .iter()
            .any(|s| s.covers(&name) && whole.covers(s))
    }

    fn enter(&mut self, name: &syn::Ident, extent: Extent, walk: impl FnOnce(&mut Self)) {
        let outer = self.function.replace(plain(name));
        if self.primary.is_some_and(|p| extent.covers(&p)) {
            self.found.in_function = self.unjudged_here(None);
        }
        walk(self);
        self.function = outer;
    }
}

/// An identifier as the program writes it (`type` for `r#type`).
fn plain(name: &syn::Ident) -> String {
    use syn::ext::IdentExt;
    name.unraw().to_string()
}

impl<'ast> Visit<'ast> for Finder<'_> {
    fn visit_item_impl(&mut self, item: &'ast syn::ItemImpl) {
        let name = match &*item.self_ty {
            syn::Type::Path(p) => p.path.segments.last().map(|s| plain(&s.ident)),
            _ => None,
        };
        let outer = std::mem::replace(&mut self.in_type, name);
        visit::visit_item_impl(self, item);
        self.in_type = outer;
    }

    fn visit_item_fn(&mut self, item: &'ast syn::ItemFn) {
        self.enter(&item.sig.ident, Extent::of_node(item), |s| {
            visit::visit_item_fn(s, item)
        });
    }

    fn visit_impl_item_fn(&mut self, item: &'ast syn::ImplItemFn) {
        self.enter(&item.sig.ident, Extent::of_node(item), |s| {
            visit::visit_impl_item_fn(s, item)
        });
    }

    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        if self.is_about(Extent::of_node(call), Extent::of_node(&call.method)) {
            let hit = self.unjudged_here(Some(&plain(&call.method)));
            self.found.at = self.found.at.take().or(hit.into_iter().next());
        }
        visit::visit_expr_method_call(self, call);
    }

    fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
        if let syn::Expr::Path(f) = &*call.func {
            let segments = &f.path.segments;
            let name = segments.last().map(|s| Extent::of_node(&s.ident));
            if name.is_some_and(|n| self.is_about(Extent::of_node(call), n)) {
                let path: Vec<String> = segments.iter().map(|s| plain(&s.ident)).collect();
                self.found.at = self.found.at.take().or(self.undeclared_item(&path));
            }
        }
        visit::visit_expr_call(self, call);
    }

    fn visit_item_use(&mut self, item: &'ast syn::ItemUse) {
        let extent = Extent::of_node(item);
        if self.primary.is_some_and(|p| extent.covers(&p)) {
            let mut names = HashMap::new();
            imported(&item.tree, &mut Vec::new(), &mut names);
            let hit = names.values().find_map(|path| self.undeclared_item(path));
            self.found.at = self.found.at.take().or(hit);
        }
    }

    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        // the arguments of `println!`, `format!`, `assert!`, `vec!`: expressions between commas
        let args = syn::punctuated::Punctuated::<syn::Expr, syn::Token![,]>::parse_terminated;
        if let Ok(args) = mac.parse_body_with(args) {
            args.iter().for_each(|arg| Visit::visit_expr(self, arg));
        }
    }
}

/// The diagnostic of an error at something the front end left open: the backend's verdict, and why it comes so late.
pub fn at_unjudged(d: Diagnostic, what: &Unjudged) -> Diagnostic {
    d.with_note(format!(
        "{}, so this is only judged when the program is compiled; {}",
        what.reason(),
        what.remedy()
    ))
}

/// The internal error for a refusal `d` (a translated backend error) of a program the front end accepts. `report`: the
/// file to attach to a bug report, named on the first error only.
pub fn internal_error(
    d: Diagnostic,
    in_function: &[Unjudged],
    report: Option<&Path>,
    first: bool,
) -> Diagnostic {
    let translated = d.origin == Origin::RustcMapped;
    let mut out = Diagnostic::error(
        INTERNAL,
        if translated {
            format!(
                "internal error: Windjammer generated code that its backend refused ({})",
                d.message
            )
        } else {
            format!("internal error: {}", d.message)
        },
    );
    out.category = Category::Internal;
    out.origin = Origin::Internal;
    out.primary_span = d.primary_span;
    out.secondary_spans = d.secondary_spans;
    if first {
        let what_to_do = match report {
            Some(p) => format!("report it with {} (it holds your sources)", p.display()),
            None => "please report it with the program".to_string(),
        };
        out.help.push(format!(
            "this is a bug in the compiler, which accepts this program: {what_to_do}"
        ));
        out.notes.push(
            "either the check missed a mistake in the program, or the generated code is wrong"
                .to_string(),
        );
    }
    if translated {
        out.help.extend(
            d.help
                .into_iter()
                .map(|h| format!("what this error usually needs: {h}")),
        );
        out.notes.push(format!(
            "the refusal reads as {} (`wj explain {}`)",
            d.code, d.code
        ));
    }
    out.notes.extend(d.notes);
    if let Some(call) = in_function.first() {
        out.notes.push(format!(
            "{}, so a mistake there would also show up as this error",
            call.reason()
        ));
    }
    out.backend = d.backend.map(|b| Backend {
        reads_as: translated.then_some(d.code),
        ..b
    });
    out
}

/// The one code of an error that is the compiler's own.
pub const INTERNAL: &str = "WJ0099";

#[cfg(test)]
mod tests {
    use super::*;

    fn call(in_type: Option<&str>, function: &str, method: &str) -> OpenCall {
        OpenCall {
            in_type: in_type.map(str::to_string),
            function: function.into(),
            on_type: None,
            method: method.into(),
            wj_line: Some(7),
        }
    }

    fn unknown(method: &str) -> Unjudged {
        Unjudged::UnknownType {
            method: method.into(),
            wj_line: Some(7),
        }
    }

    /// The place of an error at `text` of `rust`, in a program without Rust libraries.
    fn at(rust: &str, text: &str, open: &[OpenCall]) -> Place {
        place(rust, &[span(rust, text)], open, &|_, _| false)
    }

    /// The span of `text` in `rust` (its only occurrence).
    fn span(rust: &str, text: &str) -> RustcSpan {
        assert_eq!(rust.matches(text).count(), 1, "`{text}`");
        let at = rust.find(text).unwrap();
        let line_col = |i: usize| {
            (
                rust[..i].matches('\n').count() + 1,
                rust[..i].rsplit('\n').next().unwrap().chars().count() + 1,
            )
        };
        let ((line_start, column_start), (line_end, column_end)) =
            (line_col(at), line_col(at + text.len()));
        serde_json::from_value(serde_json::json!({
            "file_name": "main.rs", "byte_start": at, "byte_end": at + text.len(), "line_start": line_start, "line_end": line_end,
            "column_start": column_start, "column_end": column_end, "is_primary": true, "label": null, "text": [],
        }))
        .unwrap()
    }

    const RUST: &str = "impl Deck {\n    fn show(&self) -> i64 {\n        self.d.size() + 1\n    }\n}\nfn show(d: Deck) {\n    println!(\"{}\", d.size());\n    take(d.r#type(1), other(2));\n    let f = 3;\n}\n";

    #[test]
    fn an_error_at_an_open_call_is_found_by_type_function_and_method() {
        let open = [call(None, "show", "size"), call(None, "show", "type")];
        let at_type = Some(unknown("type"));
        assert_eq!(at(RUST, "r#type", &open).at, at_type, "the name");
        assert_eq!(at(RUST, "d.r#type(1)", &open).at, at_type, "the call");
        // its argument, its surroundings and another statement are not the call
        for other in [
            "take(d.r#type(1), other(2))",
            "other",
            "(1)",
            "let f = 3;",
            "d.size());\n    take",
        ] {
            assert_eq!(at(RUST, other, &open).at, None, "{other}");
        }
        // the same method in a function of the same name of a type is another call
        assert_eq!(at(RUST, "self.d.size()", &open).at, None);
        let of_type = [call(Some("Deck"), "show", "size")];
        let found = at(RUST, "self.d.size()", &of_type).at;
        assert_eq!(found, Some(unknown("size")));
    }

    #[test]
    fn an_open_call_in_a_macro_is_found() {
        let open = [call(None, "show", "size")];
        let line = RUST.lines().nth(6).unwrap();
        let mut s = span(RUST, "println");
        s.column_start = line.find("size").unwrap() + 1;
        s.column_end = s.column_start + 4;
        let found = place(RUST, &[s], &open, &|_, _| false);
        assert_eq!(found.at, Some(unknown("size")));
    }

    #[test]
    fn the_open_calls_of_the_function_are_listed_and_of_no_other() {
        let free = [call(None, "show", "size")];
        let of_type = [call(Some("Deck"), "show", "size")];
        let listed = |text: &str, open: &[OpenCall]| at(RUST, text, open).in_function;
        assert_eq!(listed("let f = 3;", &free), [unknown("size")]);
        assert_eq!(listed("let f = 3;", &of_type), []);
        assert_eq!(listed("+ 1", &of_type), [unknown("size")]);
        assert_eq!(listed("+ 1", &free), []);
        assert_eq!(at(RUST, "impl Deck", &free), Place::default());
        let unparsed = place("fn {", &[span(RUST, "impl Deck")], &free, &|_, _| true);
        assert_eq!(unparsed, Place::default(), "Rust that does not parse");
    }

    #[test]
    fn an_item_of_a_library_is_unjudged_unless_it_is_declared() {
        let rust = "use widget::{Widget as W, sub::Dial};\nuse other::Nope;\nfn main() {\n    let mut w = W::new(3);\n    w.grow(\"x\");\n    w.size(1);\n    let d = Dial::zero(4);\n    let t = widget::total(5);\n    let l = local(6);\n    let k = known::f(7);\n}\n";
        let on_widget = |method: &str| OpenCall {
            on_type: Some("W".into()),
            ..call(None, "main", method)
        };
        let open = [on_widget("grow"), on_widget("size")];
        let undeclared = |library: &str, item: &str| {
            ["widget", "other"].contains(&library) && item != "Widget::size"
        };
        let item = |text: &str| match place(rust, &[span(rust, text)], &open, &undeclared).at {
            Some(Unjudged::Undeclared { library, item }) => format!("{library} {item}"),
            None => String::new(),
            other => panic!("{other:?}"),
        };
        assert_eq!(item("W::new(3)"), "widget Widget::new", "a renamed import");
        assert_eq!(item("grow"), "widget Widget::grow");
        assert_eq!(item("w.size(1)"), "", "a declared method");
        assert_eq!(item("Dial::zero"), "widget sub::Dial::zero");
        assert_eq!(item("widget::total(5)"), "widget total", "a full path");
        assert_eq!(item("Nope"), "other Nope", "the import itself");
        assert_eq!(item("local(6)"), "", "a function of the program");
        assert_eq!(item("known::f(7)"), "", "another library");
        assert_eq!(item("(3)"), "", "an argument");
    }

    fn translated() -> Diagnostic {
        let mut d = Diagnostic::error("WJ0003", "mismatched types: expected `int`, found `string`")
            .with_note("a note");
        d.origin = Origin::RustcMapped;
        d.help.push("parse the text".into());
        d.backend = Some(Backend {
            tool: "rustc".into(),
            code: Some("E0308".into()),
            reads_as: None,
        });
        d
    }

    #[test]
    fn an_internal_error_keeps_the_translation_as_a_description() {
        let d = internal_error(translated(), &[], Some(Path::new("/c/r.json")), true);
        assert_eq!(
            (d.code.as_str(), d.origin, d.category),
            (INTERNAL, Origin::Internal, Category::Internal)
        );
        assert_eq!(d.message, "internal error: Windjammer generated code that its backend refused (mismatched types: expected `int`, found `string`)");
        assert!(
            d.help[0].contains("this is a bug in the compiler") && d.help[0].contains("/c/r.json"),
            "{:?}",
            d.help
        );
        assert_eq!(d.help[1], "what this error usually needs: parse the text");
        assert_eq!(
            d.notes,
            [
                "either the check missed a mistake in the program, or the generated code is wrong",
                "the refusal reads as WJ0003 (`wj explain WJ0003`)",
                "a note"
            ]
        );
        let backend = d.backend.unwrap();
        assert_eq!(
            (backend.code.as_deref(), backend.reads_as.as_deref()),
            (Some("E0308"), Some("WJ0003"))
        );
        assert!(d.fixes.is_empty());
        // the next error of the same build does not repeat what to do about it
        let next = internal_error(translated(), &[], None, false);
        assert!(
            !next.help.iter().any(|h| h.contains("bug in the compiler")),
            "{:?}",
            next.help
        );
    }

    #[test]
    fn an_open_call_in_the_function_is_named_with_its_line() {
        let d = internal_error(translated(), &[unknown("size")], None, true);
        assert!(
            d.notes
                .last()
                .unwrap()
                .contains("`size` is called on (line 7)"),
            "{:?}",
            d.notes
        );
    }

    #[test]
    fn an_internal_error_without_a_translation_reads_as_nothing() {
        let mut d = Diagnostic::error(INTERNAL, "odd");
        d.origin = Origin::Internal;
        d.backend = Some(Backend {
            tool: "rustc".into(),
            code: None,
            reads_as: None,
        });
        let d = internal_error(d, &[], None, false);
        assert_eq!(d.message, "internal error: odd");
        assert!(d.notes.is_empty(), "{:?}", d.notes);
        assert_eq!(d.backend.unwrap().reads_as, None);
    }
}
