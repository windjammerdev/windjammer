//! WJ0300-WJ0305 in `wj check`: the kernel front end's device-subset rules (`crate::kernel`), on files that
//! declare `@kernel` / `@tile` functions. `wj build` and `wj test` stop on the same diagnostics (`build_gates::stop`), so check and build agree.

use super::front::Parsed;
use crate::diagnostics::{Diagnostic, SourceIndex};

pub fn device_subset(p: &Parsed, ix: &SourceIndex, out: &mut Vec<Diagnostic>) {
    if !crate::kernel::has_kernels(&p.program) {
        return;
    }
    let spans = p.parser.span_snapshot();
    for f in crate::kernel::check(&p.program, &spans, None).findings {
        let at = match f.span {
            Some(s) => ix.span(s.byte_start, s.byte_end),
            None => ix.word_span_at(f.line.max(1), f.column.max(1)),
        };
        out.push(Diagnostic::error(f.code, f.message).at(at.with_label(f.label)).with_help(f.help).with_note(f.note));
    }
}
