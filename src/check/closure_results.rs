//! `WJ0003`: a closure that gives a value of another type than the place it stands in declares (`apply(|n| "x")` for
//! `fn apply(f: fn(int) -> int)`). Without it the interpreter stops when the call runs, and the compiled build in rustc.
//!
//! The types are the typed IR's (`ir::typed`), and the rule for what is certainly another type is there
//! (`typing::expr_types`): only a result the declaration itself spells is judged, never one that an argument or a use
//! chose, and a value whose type is not known is never reported.

use super::front::Parsed;
use crate::analyzer::AnalyzedFunction;
use crate::diagnostics::{Diagnostic, SourceIndex};
use crate::ir::node::IrFunction;

/// Can the file hold a closure? The text test can only say yes too often (`a || b`), never too rarely: a file without
/// one is not typed.
pub(super) fn may_have_closures(p: &Parsed) -> bool {
    p.text.contains('|')
}

/// The wrong closures of one file, from what the analyzer and the solver already know about it.
pub(super) fn run(
    p: &Parsed,
    analyzed: &[AnalyzedFunction<'_>],
    functions: &[IrFunction],
    out: &mut Vec<Diagnostic>,
) {
    let wrong = crate::ir::typed::type_analyzed(&p.program, analyzed, functions).wrong_results;
    if wrong.is_empty() {
        return;
    }
    let spans = p.parser.span_snapshot();
    let source = SourceIndex::new(p.file.clone(), &p.text);
    for w in wrong {
        let (declared, found) = (w.declared.spelled(), w.found.spelled());
        let message = format!(
            "mismatched types: expected `{declared}`, found `{found}` in what the closure returns"
        );
        let mut d = Diagnostic::error("WJ0003", message);
        d = match spans.expr_at(w.value) {
            Some(at) => d.at(source
                .span(at.byte_start, at.byte_end)
                .with_label(format!("expected `{declared}`, found `{found}`"))),
            None => d.with_note(format!("in {}", p.file)),
        };
        out.push(d.with_help(format!(
            "the closure stands where the program declares the result `{declared}`: change the value, or the declared function type"
        )));
    }
}
