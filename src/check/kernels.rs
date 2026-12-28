//! WJ0300-WJ0305 in `wj check`: the kernel front end's device-subset rules (`crate::kernel`), on files that
//! declare `@kernel` / `@tile` functions. `wj build` and `wj test` stop on the same diagnostics (`build_gates::stop`), so check and build agree.
//!
//! The boundary between host and device code ([`DeviceLines`]): a file that declares kernels stays in every project
//! pass (resolve, effects, taint, std names, local mutability, ...), and device code gets every host check too. The
//! one thing the host passes do not know is the kernel prelude (`crate::kernel::prelude`), which device code calls:
//! inside a device unit (a kernel, or a device function a kernel reaches, as the kernel front end decides them), an
//! unresolved-name finding (WJ0001 value, WJ0002 function, WJ0005 type) whose name the prelude declares is dropped.
//! Nothing else is.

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
        out.push(
            Diagnostic::error(f.code, f.message)
                .at(at.with_label(f.label))
                .with_help(f.help)
                .with_note(f.note),
        );
    }
}

/// The unresolved-name codes: a value (WJ0001), a function (WJ0002) or a type (WJ0005) the host passes cannot find.
const UNRESOLVED_NAME: &[&str] = &["WJ0001", "WJ0002", "WJ0005"];

/// Each kernel file's device units (1-based inclusive line ranges) and its text, with the names the kernel prelude
/// declares. Empty for a program without kernels.
pub(super) struct DeviceLines {
    files: HashMap<String, (Vec<(usize, usize)>, String)>,
    prelude: BTreeSet<String>,
}

impl DeviceLines {
    pub(super) fn of(parsed: &[&Parsed]) -> DeviceLines {
        let files: HashMap<String, (Vec<(usize, usize)>, String)> = parsed
            .iter()
            .map(|p| (p.file.clone(), (unit_lines(p), p.text.clone())))
            .filter(|(_, (r, _))| !r.is_empty())
            .collect();
        let prelude = if files.is_empty() {
            BTreeSet::new()
        } else {
            prelude_names()
        };
        DeviceLines { files, prelude }
    }

    /// Drop the diagnostics of `out[from..]` that the kernel prelude explains.
    pub(super) fn drop_device_sites(&self, out: &mut Vec<Diagnostic>, from: usize) {
        if self.files.is_empty() || from >= out.len() {
            return;
        }
        let tail = out.split_off(from);
        out.extend(tail.into_iter().filter(|d| !self.explained(d)));
    }

    /// An unresolved-name finding inside a device unit whose name (the text its span covers) the prelude declares.
    fn explained(&self, d: &Diagnostic) -> bool {
        if !UNRESOLVED_NAME.contains(&d.code.as_str()) {
            return false;
        }
        let Some(s) = d.primary_span.as_ref() else {
            return false;
        };
        let Some((units, text)) = self.files.get(&s.file) else {
            return false;
        };
        let inside = units
            .iter()
            .any(|&(a, b)| a <= s.line_start && s.line_start <= b);
        inside
            && text
                .get(s.byte_start..s.byte_end)
                .is_some_and(|name| self.prelude.contains(name))
    }
}

/// `found` (a host pass's diagnostics over `parsed`) without what the kernel prelude explains.
pub(super) fn host_only(parsed: &[&Parsed], mut found: Vec<Diagnostic>) -> Vec<Diagnostic> {
    DeviceLines::of(parsed).drop_device_sites(&mut found, 0);
    found
}

/// Every name the kernel prelude declares: its builtin functions, its enums and its device memory types.
fn prelude_names() -> BTreeSet<String> {
    let p = crate::kernel::prelude::Prelude::load();
    p.fns
        .into_keys()
        .chain(p.enums.into_keys())
        .chain(p.memory)
        .collect()
}

/// The line ranges of `p`'s device units. Which functions are device units is the front end's decision
/// (`kernel::check`: the `@kernel` / `@tile` functions and the functions they reach); each unit's range is the extent
/// the parser recorded for that item, from its first token (a decorator, or `fn`) through its closing `}`.
fn unit_lines(p: &Parsed) -> Vec<(usize, usize)> {
    if !crate::kernel::has_kernels(&p.program) {
        return Vec::new();
    }
    let device: BTreeSet<String> = crate::kernel::check(&p.program, &SpanSnapshot::default(), None)
        .units
        .into_iter()
        .map(|u| u.name)
        .collect();
    let extents = p.parser.item_spans();
    if extents.len() != p.program.items.len() {
        // no extents (span logging off): nothing is explained, so every host finding stays
        return Vec::new();
    }
    p.program
        .items
        .iter()
        .zip(extents)
        .filter_map(|(item, extent)| match (item, extent) {
            (Item::Function { decl, .. }, Some(e)) if device.contains(&decl.name) => {
                Some((e.line, e.end_line))
            }
            _ => None,
        })
        .collect()
}
