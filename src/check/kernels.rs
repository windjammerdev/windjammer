//! WJ0300-WJ0305 in `wj check`: the kernel front end's device-subset rules (`crate::kernel`), on files that
//! declare `@kernel` / `@tile` functions. `wj build` and `wj test` stop on the same diagnostics (`build_gates::stop`), so check and build agree.
//!
//! The boundary between host and device code ([`DeviceLines`]): a file that declares kernels stays in every project
//! pass (resolve, effects, taint, std names, local mutability, ...), and only its device units (the kernels and the
//! device functions they reach, as the kernel front end decides them) are the front end's. What a host pass reports
//! inside a device unit is dropped: the host passes do not know the kernel prelude that device code calls.

use super::front::Parsed;
use crate::diagnostics::{Diagnostic, SourceIndex};
use crate::parser::{Item, SpanSnapshot};
use std::collections::{BTreeSet, HashMap};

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

/// The lines (1-based, inclusive) of each file's device units. Empty for a program without kernels.
pub(super) struct DeviceLines(HashMap<String, Vec<(usize, usize)>>);

impl DeviceLines {
    pub(super) fn of(parsed: &[&Parsed]) -> DeviceLines {
        DeviceLines(parsed.iter().map(|p| (p.file.clone(), unit_lines(p))).filter(|(_, r)| !r.is_empty()).collect())
    }

    /// Drop the diagnostics of `out[from..]` whose primary span starts inside a device unit.
    pub(super) fn drop_device_sites(&self, out: &mut Vec<Diagnostic>, from: usize) {
        if self.0.is_empty() || from >= out.len() {
            return;
        }
        let tail = out.split_off(from);
        out.extend(tail.into_iter().filter(|d| !self.contains(d)));
    }

    fn contains(&self, d: &Diagnostic) -> bool {
        let Some(s) = d.primary_span.as_ref() else { return false };
        self.0.get(&s.file).is_some_and(|units| units.iter().any(|&(a, b)| a <= s.line_start && s.line_start <= b))
    }
}

/// `found` (a host pass's diagnostics over `parsed`) without what it reports inside device units.
pub(super) fn host_only(parsed: &[&Parsed], mut found: Vec<Diagnostic>) -> Vec<Diagnostic> {
    DeviceLines::of(parsed).drop_device_sites(&mut found, 0);
    found
}

/// The line ranges of `p`'s device units. Which functions are device units is the front end's decision
/// (`kernel::check`: the `@kernel` / `@tile` functions and the functions they reach). An item's location is where
/// its parse ended (the token after its closing `}`), so a top-level function owns the lines after the previous
/// item's end through its own end: its decorators, signature and body.
fn unit_lines(p: &Parsed) -> Vec<(usize, usize)> {
    if !crate::kernel::has_kernels(&p.program) {
        return Vec::new();
    }
    let device: BTreeSet<String> =
        crate::kernel::check(&p.program, &SpanSnapshot::default(), None).units.into_iter().map(|u| u.name).collect();
    let mut out = Vec::new();
    let mut prev_end = 0;
    for item in &p.program.items {
        let end = item.location().map_or(prev_end, |l| l.line).max(prev_end);
        if let Item::Function { decl, .. } = item {
            if device.contains(&decl.name) && end > prev_end {
                out.push((prev_end + 1, end));
            }
        }
        prev_end = end;
    }
    out
}
