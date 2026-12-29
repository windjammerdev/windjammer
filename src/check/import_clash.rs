//! `WJ0216`: a name of the program and a std name imported by name are both in scope under one name (`use std::math::sqrt`
//! beside the module's own `fn sqrt`). Lookup would pick one by a rule the file does not show, and the engines picked
//! differently, so neither does: one of the two is renamed, or std's is imported `as` another name.
//!
//! What counts is what an import brings into scope, never how a name is spelled: `check::std_calls` resolves each `use`
//! it walks (through aliases, groups and the program's own `pub use`), and asks here only about names bound twice. The
//! program's name is an item of the module, or an import of one of its items from another module. A std module is a
//! namespace, so it clashes with what a path can start with (a module, a type) and not with a function: `log::info(..)`
//! and `log(..)` are told apart. Not judged: a name std has but nothing imports, a `let` or a parameter (they shadow
//! names as they always do), methods, and what a `*` import brings in.

use super::locate::Locator;
use crate::diagnostics::{Diagnostic, Span};
use crate::resolve::{pub_declaration, Binding, Collected, Def, DefId, DefKind, UseDecl};
use crate::source_map::Location;
use crate::stdlib_surface::std_functions;

pub(super) const CODE: &str = "WJ0216";

/// The name `u` binds, unless it is a glob.
pub(super) fn bound(u: &UseDecl) -> Option<&str> {
    match &u.binding {
        Binding::Named(n) => Some(n),
        Binding::Glob => None,
    }
}

/// Two files can be the root of one program (`main.wj` beside `lib.wj`); a name is in scope in the file that has it.
pub(super) fn same_file(a: &Option<Location>, b: &Option<Location>) -> bool {
    matches!((a, b), (Some(a), Some(b)) if a.file == b.file)
}

/// The items of `module` named `name` that are in scope in the file of `at`: the ones it declares, and the module a file of
/// its own holds (`src/strings.wj` is `strings`, whichever file says `mod strings`, if any does).
pub(super) fn own_items(
    scopes: &Collected<'_>,
    module: DefId,
    name: &str,
    at: &Option<Location>,
) -> Vec<DefId> {
    let items = scopes
        .modules
        .get(&module)
        .and_then(|s| s.items.get(name))
        .into_iter()
        .flatten()
        .copied();
    items
        .filter(|d| {
            let def = scopes.defs.get(*d);
            def.kind == DefKind::Module
                || (def.kind != DefKind::Impl && same_file(&def.location, at))
        })
        .collect()
}

/// Whether the program's `def` and what `std::<target>` names (`["math", "sqrt"]`, or `["math"]` for the module) are one
/// name to a reader. Two items of one name are, a type beside a function included. A module is only told apart from another
/// module or a type, what a path can start with.
pub(super) fn is_one_name(def: &Def, target: &[String]) -> bool {
    match (target, def.kind) {
        ([_], _) => def.in_type_ns(),
        ([module, name], DefKind::Module) => {
            std_functions::items(module).is_some_and(|items| items.contains(&name.as_str()))
        }
        _ => true,
    }
}

/// One clash, as it is reported.
pub(super) struct Clash<'c> {
    pub name: &'c str,
    /// What `use std::<target>` imports.
    pub target: &'c [String],
    pub std_import: &'c UseDecl,
    /// The import is written in a function body.
    pub in_block: bool,
    pub own: Own<'c>,
}

/// How the program's name comes into scope.
pub(super) enum Own<'c> {
    Item(&'c Def),
    Import(&'c Def, &'c UseDecl),
}

impl<'c> Own<'c> {
    pub(super) fn def(&self) -> &'c Def {
        match self {
            Own::Item(def) | Own::Import(def, _) => def,
        }
    }
}

impl Clash<'_> {
    pub(super) fn report(
        &self,
        scopes: &Collected<'_>,
        module: DefId,
        loc: &Locator<'_>,
    ) -> Diagnostic {
        let (name, std_path) = (self.name, format!("std::{}", self.target.join("::")));
        let import = written(self.std_import);
        let place = if self.in_block {
            "the same scope"
        } else {
            "the same module"
        };
        let own_name = match &self.own {
            Own::Item(_) => format!("`{name}`"),
            Own::Import(def, _) if def.path != name => format!("`{name}` (`{}`)", def.path),
            Own::Import(..) => format!("`{name}`"),
        };
        let mut d = Diagnostic::error(
            CODE,
            format!("{own_name} clashes with `{std_path}`, which `{import}` brings into {place}"),
        );
        let own_span = match &self.own {
            Own::Item(def) if def.kind == DefKind::Module => loc.top_level_decl("mod", name, 0),
            Own::Item(def) => declared_name(loc, def),
            Own::Import(_, u) => imported_name(loc, u),
        };
        let std_span = imported_name(loc, self.std_import);
        match (own_span, std_span) {
            (Some(own), Some(std)) => {
                d = d
                    .at(own.with_label("the program's own name".to_string()))
                    .with_secondary(std.with_label(format!("`{std_path}` is imported here")));
            }
            (Some(own), None) => d = d.at(own.with_label(format!("also `{std_path}`"))),
            // the module is a file, and no line of this one names it
            (None, Some(std)) => {
                d = d.at(std.with_label(format!("also the program's own `{name}`")))
            }
            (None, None) => {}
        }
        let renamed = match std_alias(&self.own, self.target).filter(|a| is_free(scopes, module, a))
        {
            Some(alias) => format!("`use {std_path} as {alias}`"),
            None => format!("`use {std_path} as ..`"),
        };
        d.with_help(format!(
            "rename your own `{name}`, or import the std one under another name: {renamed}"
        ))
    }
}

/// The import as it is written, one name at a time (`use std::cmp::{max, min}` is `use std::cmp::min` for `min`).
fn written(u: &UseDecl) -> String {
    let path = u.segments.join("::");
    match bound(u) {
        Some(n) if u.segments.last().map(String::as_str) != Some(n) => format!("use {path} as {n}"),
        _ => format!("use {path}"),
    }
}

/// A name for std's side that reads like one of its kind, by the kind of the declaration it clashes with.
fn std_alias(own: &Own<'_>, target: &[String]) -> Option<String> {
    let name = target.last()?;
    Some(match own.def().kind {
        DefKind::Const | DefKind::Static => format!("STD_{name}"),
        DefKind::Struct
        | DefKind::Enum
        | DefKind::Trait
        | DefKind::TypeAlias
        | DefKind::Variant { .. } => format!("Std{name}"),
        _ => format!("std_{name}"),
    })
}

fn is_free(scopes: &Collected<'_>, module: DefId, name: &str) -> bool {
    scopes.modules.get(&module).is_none_or(|s| {
        !s.items.contains_key(name) && !s.uses.iter().any(|u| bound(u) == Some(name))
    })
}

fn declared_name(loc: &Locator<'_>, def: &Def) -> Option<Span> {
    let keyword = pub_declaration(def.kind).trim_start_matches("pub ");
    loc.declared_name(&def.location, keyword, &def.name)
        .or_else(|| loc.word(&def.location, &def.name))
}

fn imported_name(loc: &Locator<'_>, u: &UseDecl) -> Option<Span> {
    loc.word_in_item(&u.location, bound(u)?)
}
