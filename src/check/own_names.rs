//! `W0022`: the program declares a name that is always available (`resolve::always_available`). Its own declaration is
//! the one the name means, in every engine, so this is a warning at the declaration and never at a use.

use super::front::Parsed;
use super::locate::Locator;
use crate::diagnostics::{Diagnostic, SourceIndex};
use crate::embedded_assets::is_std_source;
use crate::resolve::{is_always_available, Def, DefKind, Ns, ResolvedProgram};
use std::collections::HashMap;

pub const CODE: &str = "W0022";

/// One warning for each such declaration in the files of `by_file` (the program's own, never a dependency's). Std's own
/// sources declare what the language makes available, so they are left out.
pub fn run(
    resolved: &ResolvedProgram<'_>,
    by_file: &HashMap<String, &Parsed>,
    out: &mut Vec<Diagnostic>,
) {
    for def in resolved.defs().iter() {
        if !takes_over(def) {
            continue;
        }
        let Some(location) = &def.location else {
            continue;
        };
        let Some(p) = by_file.get(location.file.to_string_lossy().as_ref()) else {
            continue;
        };
        if is_std_source(&p.text) {
            continue;
        }
        let name = &def.name;
        let mut d = Diagnostic::warning(
            CODE,
            format!("this `{name}` replaces the built-in `{name}` wherever it is in scope"),
        );
        let ix = SourceIndex::new(p.file.clone(), &p.text);
        if let Some(sp) = Locator::new(&ix).word(&Some(location.clone()), name) {
            d = d.at(sp.with_label("declared here"));
        }
        out.push(
            d.with_help("rename it if you meant the built-in one, which cannot be named beside it"),
        );
    }
}

/// Does `def` take over an always-available name? A method, a variant or a module does not: it is reached through its owner
/// or in a path.
fn takes_over(def: &Def) -> bool {
    !matches!(def.kind, DefKind::Variant { .. } | DefKind::Module)
        && ((def.in_value_ns() && is_always_available(&def.name, Ns::Value))
            || (def.in_type_ns() && is_always_available(&def.name, Ns::Type)))
}
