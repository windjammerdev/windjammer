//! `@derive(GpuBytes)` (`crate::gpu_bytes`, `docs/design/gpu-bytes-derive.md`): the derive is judged at the struct
//! that asks for it, so `wj check`, `wj build` and the interpreter refuse the same programs.
//!
//! - `WJ0017` (trait bound not satisfied): a field whose type the derive does not allow, a struct without named
//!   fields, or a generic struct. The derive has no byte layout to give it.
//! - `WJ0021` (duplicate definition): the struct also writes its own `to_bytes` in an `impl` block.
//! - `WJ0017` also refuses `GpuBytes` listed in `@auto(..)` (`crate::gpu_bytes::listed_in_auto`): the byte view has
//!   one spelling, `@derive(GpuBytes)`, and the fix moves the name there.

use super::front::Parsed;
use super::locate::Locator;
use super::semantic::Index;
use crate::diagnostics::{Applicability, Diagnostic, Edit, Fix, SourceIndex, Span};
use crate::gpu_bytes::{Refusal, DERIVE_NAME, METHOD};
use crate::parser::ast::core::{Expression, Item, StructDecl};
use std::collections::HashMap;

pub fn run(parsed: &[&Parsed], idx: &Index, out: &mut Vec<Diagnostic>) {
    for p in parsed {
        let six = SourceIndex::new(p.file.clone(), &p.text);
        let loc = Locator::new(&six);
        let mut seen = HashMap::new();
        items(&p.program.items, idx, &loc, &mut seen, out);
    }
}

fn items(
    items: &[Item<'_>],
    idx: &Index,
    loc: &Locator<'_>,
    seen: &mut HashMap<String, usize>,
    out: &mut Vec<Diagnostic>,
) {
    for item in items {
        match item {
            Item::Struct { decl, .. } => {
                let n = seen.entry(decl.name.clone()).or_insert(0);
                let nth = *n;
                *n += 1;
                if crate::gpu_bytes::derives(decl) {
                    judge(decl, nth, idx, loc, out);
                }
                for listed in crate::gpu_bytes::listed_in_auto(&decl.decorators) {
                    out.push(in_auto(decl, nth, listed, loc));
                }
            }
            Item::Mod { items: inner, .. } => items(inner, idx, loc, seen, out),
            _ => {}
        }
    }
}

fn judge(
    decl: &StructDecl<'_>,
    nth: usize,
    idx: &Index,
    loc: &Locator<'_>,
    out: &mut Vec<Diagnostic>,
) {
    let name = &decl.name;
    let at = loc.top_level_decl("struct", name, nth);
    let refused = if !decl.type_params.is_empty() {
        Some(format!(
            "`{name}` is generic: a GPU byte layout needs every field's type fixed"
        ))
    } else {
        match crate::gpu_bytes::refusal(decl) {
            Some(Refusal::NoNamedFields) => {
                Some(format!("`{name}` has no named fields to lay out"))
            }
            Some(Refusal::Field { name: field, .. }) => Some(format!(
                "field `{field}` of `{name}` has a type `{DERIVE_NAME}` does not allow"
            )),
            None => None,
        }
    };
    if let Some(why) = refused {
        let mut d = Diagnostic::error(
            "WJ0017",
            format!("trait bound not satisfied: `{name}: {DERIVE_NAME}`"),
        );
        if let Some(sp) = at {
            d = d.at(sp.with_label(why));
        } else {
            d = d.with_note(why);
        }
        out.push(d.with_help(format!(
            "`@derive({DERIVE_NAME})` lays out fields of type f32, f64, i8, i16, i32, i64, u8, u16, u32, u64, int, uint, float, bool (4 bytes) and fixed-size arrays of them; change the field, or drop `{DERIVE_NAME}` and write `to_bytes` yourself"
        )));
    }
    if idx
        .method_sigs
        .get(&(name.clone(), METHOD.to_string()))
        .is_some_and(|v| !v.is_empty())
    {
        let mut d = Diagnostic::error(
            "WJ0021",
            format!("the method `{METHOD}` of `{name}` is defined more than once"),
        );
        if let Some(sp) = at {
            d = d.at(sp.with_label(format!("`@derive({DERIVE_NAME})` defines `{METHOD}` here")));
        }
        out.push(d.with_help(format!("drop `{DERIVE_NAME}` from the `@derive(..)` to keep your own `{METHOD}`, or delete your `{METHOD}`")));
    }
}

/// `GpuBytes` listed in `@auto(..)`: `@auto` names Rust traits to derive, and `GpuBytes` is none, so the struct would
/// get no `to_bytes` and rustc would refuse a `#[derive(GpuBytes)]`. Refused here, with a machine-applicable fix that
/// takes the name out of `@auto(..)` and writes `@derive(GpuBytes)` on the line above.
fn in_auto(
    decl: &StructDecl<'_>,
    nth: usize,
    listed: &Expression<'_>,
    loc: &Locator<'_>,
) -> Diagnostic {
    let name = &decl.name;
    let written = match listed {
        Expression::Identifier { name, .. } => name.as_str(),
        _ => DERIVE_NAME,
    };
    let mut d = Diagnostic::error(
        "WJ0017",
        format!(
            "trait bound not satisfied: `{name}: {DERIVE_NAME}` cannot be asked for in `@auto(..)`"
        ),
    );
    let at = loc
        .word(&listed.location(), written)
        .filter(|sp| loc.ix.text().get(sp.byte_start..sp.byte_end) == Some(written));
    let label = format!("`@auto(..)` derives Rust traits; `{DERIVE_NAME}` is asked for with `@derive({DERIVE_NAME})`");
    match &at {
        Some(sp) => d = d.at(sp.clone().with_label(label)),
        None => match loc.top_level_decl("struct", name, nth) {
            Some(sp) => d = d.at(sp.with_label(label)),
            None => d = d.with_note(label),
        },
    }
    d = d.with_help(format!(
        "write `@derive({DERIVE_NAME})` above the struct and drop `{written}` from `@auto(..)`"
    ));
    match at.and_then(|sp| move_to_derive(loc.ix, &sp)) {
        Some(edits) => d.with_fix(Fix {
            description: format!("move `{written}` from `@auto(..)` to `@derive({DERIVE_NAME})`"),
            applicability: Applicability::MachineApplicable,
            edits,
        }),
        None => d,
    }
}

/// The edits that take the name at `sp` out of its `@auto(..)` list (with its comma, or the whole `(..)` when it is
/// the only entry) and insert `@derive(GpuBytes)` on its own line, at the indentation of the line holding `@auto`.
fn move_to_derive(six: &SourceIndex<'_>, sp: &Span) -> Option<Vec<Edit>> {
    let text = six.text();
    let (start, end) = (sp.byte_start, sp.byte_end);
    let before = text.get(..start)?;
    let after = text.get(end..)?;
    let open = before.trim_end();
    let close = after.trim_start();
    let (from, to) = if open.ends_with('(') && close.starts_with(')') {
        // the only entry: `@auto(GpuBytes)` becomes `@auto`
        (open.len() - 1, text.len() - close.len() + 1)
    } else if let Some(rest) = close.strip_prefix(',') {
        // `GpuBytes, Clone`: drop the name, the comma and the space after it
        (start, text.len() - rest.trim_start().len())
    } else if open.ends_with(',') {
        // `Clone, GpuBytes`: drop the comma before the name and the name
        (open.len() - 1, end)
    } else {
        return None;
    };
    let line_start = before.rfind('\n').map_or(0, |i| i + 1);
    let indent: String = text[line_start..]
        .chars()
        .take_while(|c| *c == ' ' || *c == '\t')
        .collect();
    let line_start_at_auto = text[line_start..start].trim_start().starts_with('@');
    if !line_start_at_auto {
        return None;
    }
    Some(vec![
        Edit {
            span: six.span(line_start, line_start),
            replacement: format!("{indent}@derive({DERIVE_NAME})\n"),
        },
        Edit {
            span: six.span(from, to),
            replacement: String::new(),
        },
    ])
}
