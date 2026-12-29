//! What a backend refusal means once the front end has accepted the program (ADR-0042 section 3).
//!
//! The front end is the judge of a program. When it accepts one and the Rust generated from it does not compile, the
//! compiler is at fault: it missed a mistake or generated wrong code. Such an error is `WJ0099`, and the translation of
//! the backend's own error is kept as a description of it. One kind of call is judged by the backend on purpose: a method
//! call on a value whose type the compiler does not know ([`OpenCall`]). An error at one of those keeps its translation.

use super::model::{Backend, Category, Diagnostic, Origin};
use crate::error_mapper::RustcSpan;
use crate::source_map::OpenCall;
use std::path::Path;
use syn::spanned::Spanned;
use syn::visit::{self, Visit};

/// Where an error lies with respect to the calls the front end left open.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Place {
    /// The error is about this call.
    pub at: Option<OpenCall>,
    /// The open calls of the function the error is in.
    pub in_function: Vec<OpenCall>,
}

/// The [`Place`] of an error the backend located at `spans` of the generated file `rust`, whose open calls are `open`.
pub fn place(rust: &str, spans: &[RustcSpan], open: &[OpenCall]) -> Place {
    if open.is_empty() {
        return Place::default();
    }
    let Ok(file) = syn::parse_file(rust) else {
        return Place::default();
    };
    let mut finder = Finder {
        spans: spans.iter().map(Extent::of_backend).collect(),
        primary: spans.iter().find(|s| s.is_primary).map(Extent::of_backend),
        open,
        in_type: None,
        function: None,
        found: Place::default(),
    };
    finder.visit_file(&file);
    finder.found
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
    in_type: Option<String>,
    function: Option<String>,
    found: Place,
}

impl Finder<'_> {
    fn open_calls_here(&self) -> impl Iterator<Item = &OpenCall> {
        self.open
            .iter()
            .filter(|c| Some(&c.function) == self.function.as_ref() && c.in_type == self.in_type)
    }

    fn enter(&mut self, name: &syn::Ident, extent: Extent, walk: impl FnOnce(&mut Self)) {
        let outer = self.function.replace(plain(name));
        if self.primary.is_some_and(|p| extent.covers(&p)) {
            self.found.in_function = self.open_calls_here().cloned().collect();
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
        let (whole, name) = (Extent::of_node(call), Extent::of_node(&call.method));
        // the name, the call or its result: an error about a larger expression that merely holds the call is not about it
        if self
            .spans
            .iter()
            .any(|s| s.covers(&name) && whole.covers(s))
        {
            let method = plain(&call.method);
            let hit = self.open_calls_here().find(|c| c.method == method).cloned();
            self.found.at = self.found.at.take().or(hit);
        }
        visit::visit_expr_method_call(self, call);
    }

    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        // the arguments of `println!`, `format!`, `assert!`, `vec!`: expressions between commas
        let args = syn::punctuated::Punctuated::<syn::Expr, syn::Token![,]>::parse_terminated;
        if let Ok(args) = mac.parse_body_with(args) {
            args.iter().for_each(|arg| Visit::visit_expr(self, arg));
        }
    }
}

/// The diagnostic of an error at a call the front end left open: the backend's verdict, and why it comes so late.
pub fn at_open_call(d: Diagnostic, call: &OpenCall) -> Diagnostic {
    d.with_note(format!(
        "`wj check` does not know the type of the value `{}` is called on, so this call is only judged when the program is compiled; a declared type (`let value: T = ..`) lets the check judge it",
        call.method
    ))
}

/// The internal error for a refusal `d` (a translated backend error) of a program the front end accepts. `report`: the
/// file to attach to a bug report, named on the first error only.
pub fn internal_error(
    d: Diagnostic,
    in_function: &[OpenCall],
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
        let file = report.map(|p| {
            format!(
                " Report it with {} (it holds your sources: read it first).",
                p.display()
            )
        });
        out.help.push(format!(
            "this is a bug in the compiler: Windjammer accepts this program, so either the check missed a mistake in it or the generated code is wrong.{}",
            file.unwrap_or_default()
        ));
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
        let line = call
            .wj_line
            .map(|l| format!(" (line {l})"))
            .unwrap_or_default();
        out.notes.push(format!(
            "`wj check` does not know the type of the value `{}` is called on{line}, so a mistake there would also show up as this error",
            call.method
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
            method: method.into(),
            wj_line: Some(7),
        }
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
        let at = |text: &str| place(RUST, &[span(RUST, text)], &open).at.map(|c| c.method);
        // the name, the call, inside a macro, a raw identifier
        assert_eq!(
            at("d.size());\n    take").as_deref(),
            None,
            "a span past the call is not the call's"
        );
        assert_eq!(at("r#type").as_deref(), Some("type"));
        assert_eq!(at("d.r#type(1)").as_deref(), Some("type"));
        // its argument, its surroundings and another statement are not the call
        assert_eq!(at("take(d.r#type(1), other(2))"), None);
        assert_eq!(at("other"), None);
        assert_eq!(at("(1)"), None);
        assert_eq!(at("let f = 3;"), None);
        // the same method in a function of the same name of a type is another call
        assert_eq!(at("self.d.size()"), None);
        let of_type = [call(Some("Deck"), "show", "size")];
        assert!(place(RUST, &[span(RUST, "self.d.size()")], &of_type)
            .at
            .is_some());
    }

    #[test]
    fn an_open_call_in_a_macro_is_found() {
        let open = [call(None, "show", "size")];
        let line = RUST.lines().nth(6).unwrap();
        let mut s = span(RUST, "println");
        s.column_start = line.find("size").unwrap() + 1;
        s.column_end = s.column_start + 4;
        assert!(place(RUST, &[s], &open).at.is_some());
    }

    #[test]
    fn the_open_calls_of_the_function_are_listed_and_of_no_other() {
        let open = [
            call(None, "show", "size"),
            call(Some("Deck"), "show", "size"),
        ];
        assert_eq!(
            place(RUST, &[span(RUST, "let f = 3;")], &open).in_function,
            open[..1]
        );
        assert_eq!(
            place(RUST, &[span(RUST, "+ 1")], &open).in_function,
            open[1..]
        );
        assert_eq!(
            place(RUST, &[span(RUST, "impl Deck")], &open),
            Place::default()
        );
        assert_eq!(
            place("fn {", &[span(RUST, "impl Deck")], &open),
            Place::default(),
            "Rust that does not parse"
        );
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
        let d = internal_error(translated(), &[call(None, "show", "size")], None, true);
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
        let d = internal_error(d, &[], None, true);
        assert_eq!(d.message, "internal error: odd");
        assert!(d.notes.is_empty(), "{:?}", d.notes);
        assert_eq!(d.backend.unwrap().reads_as, None);
    }
}
