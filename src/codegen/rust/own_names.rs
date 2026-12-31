//! Which of the always-available names (`resolve::always_available`: `println`, `HashMap`) the program has taken over in
//! each module of the file being generated. The one resolver decides, from what the module declares and imports; a name it
//! has not taken over is the built-in one, whatever another module calls its own.

use super::pattern_constants::{inline_modules, PackageConstants};
use super::CodeGenerator;
use crate::parser::{Expression, Item, Program, Statement};
use crate::resolve::{
    always_available, expand_use, is_always_available, names_std, rust_path, Binding, Lookups, Ns,
};
use std::collections::{BTreeMap, BTreeSet};

/// The names one module has taken over.
#[derive(Debug, Default)]
pub(crate) struct OwnNames {
    values: BTreeSet<&'static str>,
    types: BTreeSet<&'static str>,
    /// The module has a `*` import of something outside of the program, which may bring any name in.
    open: bool,
}

impl OwnNames {
    fn has(&self, name: &str, ns: Ns) -> bool {
        match ns {
            Ns::Type => self.types.contains(name),
            Ns::Value => self.values.contains(name),
        }
    }
}

/// Inline module path (empty for the file itself) -> the names taken over there.
pub(crate) type FileOwnNames = BTreeMap<Vec<String>, OwnNames>;

/// What the `use` statements of the function body being generated do to the always-available names.
#[derive(Debug, Default)]
pub(crate) struct BodyOwnNames {
    named: BTreeSet<String>,
    glob: bool,
}

/// Does an import of `path` under `name` bring in std's own item of that name (`use std::collections::HashMap`)?
fn is_std_item(path: &[String], name: &str) -> bool {
    names_std(path) && path.last().is_some_and(|last| last == name)
}

/// What the items of a package may have taken over, before any scope is asked.
#[derive(Debug, Default)]
pub(crate) struct TakenOver {
    names: BTreeSet<String>,
    unseen_glob: bool,
}

impl TakenOver {
    /// Note the always-available name `item` declares or imports, if it does.
    pub(super) fn note(&mut self, item: &Item<'_>) {
        match item {
            Item::Function { decl, .. } => self.note_name(&decl.name),
            Item::Struct { decl, .. } => self.note_name(&decl.name),
            Item::Enum { decl, .. } => self.note_name(&decl.name),
            Item::Trait { decl, .. } => self.note_name(&decl.name),
            Item::TypeAlias { name, .. } | Item::Const { name, .. } | Item::Static { name, .. } => {
                self.note_name(name)
            }
            Item::Use { path, alias, .. } => {
                for import in expand_use(path, alias, false, &None) {
                    match &import.binding {
                        Binding::Named(name) if is_std_item(&import.segments, name) => {}
                        Binding::Named(name) => self.note_name(name),
                        Binding::Glob => self.unseen_glob |= !names_std(&import.segments),
                    }
                }
            }
            _ => {}
        }
    }

    fn note_name(&mut self, name: &str) {
        if is_always_available(name, Ns::Value) || is_always_available(name, Ns::Type) {
            self.names.insert(name.to_string());
        }
    }

    fn is_empty(&self) -> bool {
        self.names.is_empty() && !self.unseen_glob
    }
}

impl<'ast> CodeGenerator<'ast> {
    /// Record what the file at `module` has taken over.
    pub(super) fn set_own_names(
        &mut self,
        package: &PackageConstants<'_>,
        module: &[String],
        program: &Program<'_>,
    ) {
        let mut found = FileOwnNames::new();
        let taken_over = package.taken_over();
        if !taken_over.is_empty() {
            let scopes = Lookups::new(package.scopes());
            for path in inline_modules(program) {
                let Some(at) = scopes.module_at(&[module, path.as_slice()].concat()) else {
                    continue;
                };
                let taken = |ns| -> BTreeSet<&'static str> {
                    always_available(ns)
                        .into_iter()
                        .filter(|name| scopes.replaces_always_available(at, name, ns))
                        .collect()
                };
                let names = OwnNames {
                    values: taken(Ns::Value),
                    types: taken(Ns::Type),
                    open: scopes.has_unseen_glob(at),
                };
                found.insert(path, names);
            }
        }
        let own = found.get(&Vec::new());
        self.idiom.built_ins_to_import = [Ns::Type, Ns::Value]
            .into_iter()
            .flat_map(|ns| always_available(ns).into_iter().map(move |name| (name, ns)))
            .filter(|(name, ns)| {
                taken_over.names.contains(*name) && !own.is_some_and(|own| own.has(name, *ns))
            })
            .filter_map(|(name, ns)| rust_path(name, ns))
            .collect();
        self.idiom.own_names = Some(found);
    }

    /// Beside `use super::*`: imports by name of the built-ins that another file of the package has taken over and this one
    /// has not. A `*` import wins over Rust's prelude, so the parent's own `Option` would otherwise be this file's too.
    pub(super) fn built_in_imports(&self, already: &str) -> String {
        let missing = self
            .idiom
            .built_ins_to_import
            .iter()
            .filter(|path| !already.contains(&format!("use {path};")));
        missing
            .map(|path| format!("#[allow(unused_imports)]\nuse {path};\n"))
            .collect()
    }

    /// Is the always-available type `name` one the file itself declares or imports?
    pub(super) fn file_owns_type(&self, name: &str) -> bool {
        self.names_in(&[])
            .is_some_and(|own| own.has(name, Ns::Type))
    }

    /// The same, asked from the module being generated.
    pub(super) fn module_owns_type(&self, name: &str) -> bool {
        self.names_in(&self.current_module_path)
            .is_some_and(|own| own.has(name, Ns::Type))
    }

    /// How generated code that means the built-in type `name` writes it: by its path where some module of the file has taken
    /// the name over.
    pub(super) fn built_in_type_path(&self, name: &str) -> String {
        let taken_over = self
            .idiom
            .own_names
            .iter()
            .flat_map(BTreeMap::values)
            .any(|own| own.has(name, Ns::Type));
        rust_path(name, Ns::Type)
            .filter(|_| taken_over)
            .unwrap_or_else(|| name.to_string())
    }

    /// Does `name(..)`, called here, name something of the program's own? `None` when the name is not always available, or
    /// when a `*` import of something outside of the program may bring it in.
    pub(super) fn call_names_own_item(&self, name: &str) -> Option<bool> {
        if !is_always_available(name, Ns::Value) {
            return None;
        }
        let local = self.current_function_params.iter().any(|p| p.name == name)
            || self
                .local_variable_scopes
                .iter()
                .any(|scope| scope.contains(name));
        let body = &self.idiom.body_own_names;
        let module = self.names_in(&self.current_module_path);
        if local || body.named.contains(name) || module.is_some_and(|own| own.has(name, Ns::Value))
        {
            return Some(true);
        }
        // nothing was recorded for this module, unless no module of the program takes a name over
        let known = match module {
            Some(own) => !own.open,
            None => self
                .idiom
                .own_names
                .as_ref()
                .is_some_and(BTreeMap::is_empty),
        };
        (known && !body.glob).then_some(false)
    }

    fn names_in(&self, module: &[String]) -> Option<&OwnNames> {
        self.idiom.own_names.as_ref()?.get(module)
    }

    /// The `use` statements of a function body, in scope for that body only. Returns what [`Self::leave_body_names`] puts
    /// back.
    pub(super) fn enter_body_names(&mut self, body: &[&Statement<'_>]) -> BodyOwnNames {
        let mut own = BodyOwnNames::default();
        for statement in body {
            let Statement::Use { path, alias, .. } = statement else {
                continue;
            };
            for import in expand_use(path, alias, false, &None) {
                match import.binding {
                    Binding::Named(name) if is_std_item(&import.segments, &name) => {}
                    Binding::Named(name) => {
                        own.named.insert(name);
                    }
                    Binding::Glob => own.glob |= !names_std(&import.segments),
                }
            }
        }
        std::mem::replace(&mut self.idiom.body_own_names, own)
    }

    pub(super) fn leave_body_names(&mut self, outer: BodyOwnNames) {
        self.idiom.body_own_names = outer;
    }

    /// Is `expr` a call of a built-in that gives no value (`println`, `assert_eq`) or never returns (`panic`)?
    pub(super) fn calls_unit_built_in(&self, expr: &Expression<'_>) -> bool {
        let own = matches!(expr, Expression::Call { function: Expression::Identifier { name, .. }, .. } if self.call_names_own_item(name) == Some(true));
        !own && super::intrinsic_lowering::expression_is_unit_or_diverging_intrinsic(expr)
    }
}
