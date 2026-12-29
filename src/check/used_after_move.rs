//! WJ0007 from the IR (`ir::use_after_move`): a value read again after it was moved, refused by `wj check` and
//! therefore by every engine. The IR decides; this file words the answer and finds its place in the source.

use super::front::Parsed;
use crate::analyzer::{AnalyzedFunction, SignatureRegistry};
use crate::diagnostics::{Diagnostic, SourceIndex, Span};
use crate::ir::stdlib_tables::StdlibTables;
use crate::ir::use_after_move::{find, Facts, MovedThenRead, Taken, Whole};
use crate::ir::IrModule;
use crate::parser::ast::core::{Expression, Statement};
use crate::parser::span_log::SpanSnapshot;

/// The WJ0007 diagnostics of one file; `module` is its IR, lowered with the types of its reads.
pub(super) fn run(
    p: &Parsed,
    analyzed: &[AnalyzedFunction<'static>],
    module: &IrModule,
    registry: &SignatureRegistry,
    tables: &StdlibTables,
) -> Vec<Diagnostic> {
    let facts = Facts::new(&p.program, analyzed, module, registry, &tables.core_surface);
    let found = find(&facts);
    if found.is_empty() {
        return Vec::new();
    }
    let at = Places {
        spans: p.parser.span_snapshot(),
        text: &p.text,
        ix: SourceIndex::new(p.file.clone(), &p.text),
    };
    found.iter().map(|m| diagnostic(m, &at)).collect()
}

struct Places<'t> {
    spans: SpanSnapshot,
    text: &'t str,
    ix: SourceIndex<'t>,
}

impl Places<'_> {
    fn of(&self, e: &Expression<'_>) -> Option<Span> {
        self.spans
            .expr(e)
            .map(|s| self.ix.span(s.byte_start, s.byte_end))
    }

    /// `drain` of `drain(v)`, `v.close` of `v.close()`.
    fn callee(&self, call: &Expression<'_>) -> Option<Span> {
        match call {
            Expression::Call { function, .. } => self.of(function),
            Expression::MethodCall { object, method, .. } => {
                let object = self.spans.expr(object)?;
                let name =
                    object.byte_end + self.text.get(object.byte_end..)?.find(method.as_str())?;
                Some(self.ix.span(object.byte_start, name + method.len()))
            }
            _ => None,
        }
    }

    /// The keyword a loop starts with, after its label.
    fn loop_keyword(&self, stmt: &Statement<'_>) -> Option<Span> {
        let start = self.spans.stmt(stmt)?.byte_start;
        let rest = self.text.get(start..)?;
        let label = if rest.starts_with('\'') {
            rest.find(':').map_or(0, |n| n + 1)
        } else {
            0
        };
        let blank = rest[label..].len() - rest[label..].trim_start().len();
        let keyword = start + label + blank;
        let len = self.text[keyword..]
            .find(|c: char| !c.is_alphanumeric())
            .unwrap_or(0);
        Some(self.ix.span(keyword, keyword + len))
    }
}

fn last_segment(path: &str) -> &str {
    path.rsplit("::").next().unwrap_or(path)
}

fn diagnostic(m: &MovedThenRead<'_, '_>, at: &Places<'_>) -> Diagnostic {
    let v = &m.var;
    let moved = std::iter::once(v.as_str())
        .chain(m.path.iter().map(String::as_str))
        .collect::<Vec<_>>()
        .join(".");
    let by = match &m.how {
        Taken::Receiver { method } => format!("`{moved}.{}()`", last_segment(method)),
        Taken::Argument { callee } => format!("the call to `{}`", last_segment(callee)),
        Taken::Let { to } => format!("`let {to} = {moved}`"),
        Taken::Assigned { to } => format!("`{to} = {moved}`"),
        Taken::Element { of: Whole::List } => "putting it in a list".to_string(),
        Taken::Element { of: Whole::Tuple } => "putting it in a tuple".to_string(),
        Taken::Element { of: Whole::Map } => "putting it in a map".to_string(),
        Taken::Element {
            of: Whole::Named(n),
        } => format!("putting it in `{}`", last_segment(n)),
        Taken::LoopList => "the list in the `for` header".to_string(),
    };
    let what = match m.again_in {
        Some(_) => format!("`{v}` is moved by {by} in every iteration of the loop"),
        None => format!("`{v}` is used after {by} consumed it"),
    };
    let why = match (&m.how, m.path.last()) {
        (Taken::Receiver { method }, _) => format!(": `{method}` takes ownership of its receiver"),
        (_, Some(field)) => format!(" (its field `{field}` is gone)"),
        (Taken::Argument { .. }, None) => " (its parameter takes ownership)".to_string(),
        _ => String::new(),
    };
    let help = match &m.how {
        Taken::Receiver { method } => format!(
            "use the value `{}` returns, or move the later use of `{v}` before the call",
            last_segment(method)
        ),
        Taken::Argument { .. } => format!(
            "make the call the last use of `{v}`, or move the later use of `{v}` before the call"
        ),
        Taken::Let { to } | Taken::Assigned { to } if m.path.is_empty() => {
            format!("use `{to}` from here on")
        }
        Taken::LoopList => {
            format!("bind the list with `let` and loop over that, or write `{v}.clone()` in it")
        }
        _ => {
            format!("make this the last use of `{moved}`, or move the later use of `{v}` before it")
        }
    };
    let note = match &m.how {
        Taken::LoopList => "a list written in a `for` header takes its elements as they are: nothing copies them there, although the value is read again",
        _ => "the compiler copies a value that is used again, but this value holds something that cannot be copied (a channel end, a handle), so it cannot be used after it was consumed",
    };
    let span = match (&m.how, m.call) {
        (Taken::Receiver { .. } | Taken::Argument { .. }, Some(call)) => {
            at.callee(call).or_else(|| at.of(m.at))
        }
        _ => at.of(m.at),
    };
    let mut d = Diagnostic::error("WJ0007", format!("{what}{why}"))
        .with_help(help)
        .with_note(note);
    if let Some(l) = m.again_in.and_then(|s| at.loop_keyword(s)) {
        d = d.with_secondary(l.with_label("the loop that repeats the move"));
    }
    match span {
        Some(s) => d.at(s.with_label("moved here")),
        None => d,
    }
}
