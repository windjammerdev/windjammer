//! `@derive(GpuBytes)` (`crate::gpu_bytes`, `docs/design/gpu-bytes-derive.md`): the derive is judged at the struct
//! that asks for it, so `wj check`, `wj build` and the interpreter refuse the same programs.
//!
//! - `WJ0017` (trait bound not satisfied): a field whose type the derive does not allow, a struct without named
//!   fields, or a generic struct. The derive has no byte layout to give it.
//! - `WJ0021` (duplicate definition): the struct also writes its own `to_bytes` in an `impl` block.

use super::front::Parsed;
use super::locate::Locator;
use super::semantic::Index;
use crate::diagnostics::{Diagnostic, SourceIndex};
use crate::gpu_bytes::{Refusal, DERIVE_NAME, METHOD};
use crate::parser::ast::core::{Item, StructDecl};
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
