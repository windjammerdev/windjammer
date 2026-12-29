//! What the walk asks: which use consumes a value, and whether that value is moved there or copied.

use crate::analyzer::{AnalyzedFunction, SignatureRegistry};
use crate::ir::constraint_gen::expand_aliases;
use crate::ir::formal_predicates::type_is_owned_string;
use crate::ir::pipeline::IrModule;
use crate::ir::safety_type::{BaseType, OwnedType};
use crate::ir::IrFunction;
use crate::parser::ast::core::{EnumDecl, EnumVariantData, Expression, Item, StructDecl};
use crate::parser::{Program, Type};
use crate::type_classification as classify;
use crate::typing::core_surface::{is_element_container, is_map_container, CoreSurface};
use std::collections::HashMap;

/// A function of the file with its solved modes.
#[derive(Clone, Copy)]
pub(super) struct Function<'a, 'ast> {
    pub analyzed: &'a AnalyzedFunction<'ast>,
    pub ir: &'a IrFunction,
}

/// A type the file declares.
enum Declared<'a, 'ast> {
    Struct(&'a StructDecl<'ast>),
    Enum(&'a EnumDecl),
}

/// Declarations by name; `None` for a name declared twice (nested modules), which is then not judged.
type ByName<'a, T> = HashMap<String, Option<T>>;

/// The facts of one file: its declarations, the solver's modes and the declared types of the reads.
pub struct Facts<'a, 'ast> {
    functions: Vec<Function<'a, 'ast>>,
    by_name: ByName<'a, usize>,
    types: ByName<'a, Declared<'a, 'ast>>,
    registry: &'a SignatureRegistry,
    surface: &'a CoreSurface,
}

/// Structs and enums nested deeper than this are not looked into.
const DEPTH: u8 = 6;

impl<'a, 'ast> Facts<'a, 'ast> {
    /// `module` is the IR of `analyzed`, lowered with [`crate::ir::IrPipeline::with_read_types`].
    pub fn new(
        program: &'a Program<'ast>,
        analyzed: &'a [AnalyzedFunction<'ast>],
        module: &'a IrModule,
        registry: &'a SignatureRegistry,
        surface: &'a CoreSurface,
    ) -> Self {
        let functions: Vec<_> = analyzed
            .iter()
            .zip(&module.functions)
            .map(|(analyzed, ir)| Function { analyzed, ir })
            .collect();
        let mut by_name = HashMap::new();
        for (i, f) in functions.iter().enumerate() {
            declare(
                &mut by_name,
                qualified(&f.analyzed.module_path, &f.ir.name),
                i,
            );
        }
        let mut types = HashMap::new();
        declare_types(&program.items, &mut types);
        Self {
            functions,
            by_name,
            types,
            registry,
            surface,
        }
    }

    pub(super) fn functions(&self) -> impl Iterator<Item = Function<'a, 'ast>> + '_ {
        self.functions.iter().copied()
    }

    /// The function of this file a path written in `from` names: its own module's, else the one it imports.
    pub(super) fn callee(
        &self,
        from: Function<'a, 'ast>,
        path: &str,
    ) -> Option<Function<'a, 'ast>> {
        let path = match (path.strip_prefix("Self::"), &from.analyzed.decl.parent_type) {
            (Some(rest), Some(ty)) => format!("{ty}::{rest}"),
            _ => path.strip_prefix("crate::").unwrap_or(path).to_string(),
        };
        let own = self
            .by_name
            .get(&qualified(&from.analyzed.module_path, &path));
        let found = own.or_else(|| self.by_name.get(from.analyzed.imported_paths.get(&path)?));
        found.copied().flatten().map(|i| self.functions[i])
    }

    /// The method `Type::method` this file declares for a receiver of type `receiver`.
    pub(super) fn method(
        &self,
        from: Function<'a, 'ast>,
        receiver: &Type,
        method: &str,
    ) -> Option<Function<'a, 'ast>> {
        let name = classify::type_to_registry_base(receiver)?;
        self.types.get(&name)?.as_ref()?;
        self.callee(from, &format!("{name}::{method}"))
    }

    /// The solver gave this parameter (or `self`) the value itself, not a view of it.
    pub(super) fn owns_parameter(&self, f: Function<'a, 'ast>, name: &str) -> bool {
        f.ir.param_types
            .get(name)
            .is_some_and(|t| matches!(t.ownership, OwnedType::Owned))
    }

    /// `receiver.method(.., v, ..)` of a std type, where the declared parameter takes the value (`push(value: T)`).
    pub(super) fn std_method_takes(&self, receiver: &Type, method: &str, index: usize) -> bool {
        let Some(sig) = self.surface.method_signature(receiver, method, &[]) else {
            return false;
        };
        sig.params
            .get(index)
            .is_some_and(|t| !matches!(t, Type::Reference(_) | Type::MutableReference(_)))
    }

    /// A std function declared to never return (`process::exit`), as `from` names it.
    pub(super) fn never_returns(&self, from: Function<'a, 'ast>, path: &str) -> bool {
        let (first, rest) = path
            .split_once("::")
            .map_or((path, None), |(a, b)| (a, Some(b)));
        let named = match (from.analyzed.imported_paths.get(first), rest) {
            (Some(module), Some(rest)) => format!("{module}::{rest}"),
            (Some(function), None) => function.clone(),
            (None, _) => path.to_string(),
        };
        named
            .strip_prefix("std::")
            .is_some_and(|f| self.registry.never_returns(f))
    }

    /// The type the declarations give the variable read at `e`.
    pub(super) fn read_type(&self, f: Function<'a, 'ast>, e: &Expression<'ast>) -> Option<Type> {
        let Expression::Identifier {
            name,
            location: Some(l),
        } = e
        else {
            return None;
        };
        let declared = f.ir.read_types.get(&(l.line, l.column));
        let declared = declared.or_else(|| {
            f.analyzed
                .decl
                .parameters
                .iter()
                .find(|p| p.name == *name)
                .map(|p| &p.type_)
        });
        declared.map(|t| expand_aliases(t, &f.analyzed.type_aliases))
    }

    /// The solver's type of a local the declarations do not type (`let a = b + c`): text only, the one it is sure of.
    pub(super) fn solved_type(&self, f: Function<'a, 'ast>, name: &str) -> Option<Type> {
        let t = f.ir.local_types.get(name)?;
        (matches!(t.ownership, OwnedType::Owned) && t.base == BaseType::String)
            .then_some(Type::String)
    }

    /// The type of `whole.part`: a declared field, or a tuple position.
    pub(super) fn part_type(&self, whole: &Type, part: &str) -> Option<Type> {
        if let Type::Tuple(parts) = whole {
            return part
                .parse::<usize>()
                .ok()
                .and_then(|i| parts.get(i))
                .cloned();
        }
        let base = classify::type_to_registry_base(whole)?;
        let Some(Declared::Struct(decl)) = self.types.get(&base)?.as_ref() else {
            return None;
        };
        decl.fields
            .iter()
            .find(|x| x.name == *part)
            .map(|x| x.field_type.clone())
    }

    /// What a call of `f` gives its caller.
    pub(super) fn return_type(&self, f: Function<'a, 'ast>) -> Option<Type> {
        match (
            f.analyzed.decl.return_type.as_ref()?,
            &f.analyzed.decl.parent_type,
        ) {
            (Type::Custom(own), Some(ty)) if own == "Self" => Some(Type::Custom(ty.clone())),
            (t, _) => Some(expand_aliases(t, &f.analyzed.type_aliases)),
        }
    }

    /// The enum a variant path (`Mail::Full`) belongs to.
    pub(super) fn variant_type(&self, path: &str) -> Option<Type> {
        let owner = path.rsplit_once("::")?.0;
        let declared = self.types.get(classify::type_name_leaf(owner))?.as_ref()?;
        matches!(declared, Declared::Enum(_)).then(|| Type::Custom(owner.to_string()))
    }

    pub(super) fn std_method_returns(&self, receiver: &Type, method: &str) -> Option<Type> {
        self.surface.method_signature(receiver, method, &[])?.ret
    }

    /// `v.unwrap()` of a std type gives away what `v` holds: the declared result carries a value nothing can copy, so
    /// it can only be the one `v` had. A method that changes `v` in place (`pop`) leaves `v` usable.
    pub(super) fn std_method_empties(
        &self,
        f: Function<'a, 'ast>,
        receiver: &Type,
        method: &str,
    ) -> bool {
        self.surface.changes_receiver(receiver, method) == Some(false)
            && self.cannot_be_copied(f, receiver)
            && self
                .std_method_returns(receiver, method)
                .is_some_and(|t| self.cannot_be_copied(f, &t))
    }

    /// No copy of a `ty` exists: it is, or holds, a channel end, a handle, a lock or a trait object.
    pub(super) fn cannot_be_copied(&self, f: Function<'a, 'ast>, ty: &Type) -> bool {
        self.uncopyable(f, ty, 0)
    }

    /// A `ty` passes on as a whole: it owns text, a collection or something that cannot be copied. A type of plain
    /// numbers is copied everywhere.
    pub(super) fn is_moved_whole(&self, f: Function<'a, 'ast>, ty: &Type) -> bool {
        self.moved_whole(f, ty, 0)
    }

    fn uncopyable(&self, f: Function<'a, 'ast>, ty: &Type, depth: u8) -> bool {
        let inside = |t: &Type| self.uncopyable(f, t, depth + 1);
        match ty {
            _ if depth > DEPTH => false,
            Type::TraitObject(_) => true,
            // a stored function is a boxed closure; one held by a local may be a plain function
            Type::FunctionPointer { .. } | Type::ClosureTrait { .. } => depth > 0,
            Type::Vec(t) | Type::Option(t) | Type::Array(t, _) => inside(t),
            Type::Result(a, b) => inside(a) || inside(b),
            Type::Tuple(ts) => ts.iter().any(inside),
            Type::Custom(name) => self.named_uncopyable(f, name, depth),
            Type::Parameterized(name, args) => {
                !classify::is_shared_ownership_wrapper(name)
                    && (args.iter().any(inside) || self.named_uncopyable(f, name, depth))
            }
            _ => false,
        }
    }

    fn named_uncopyable(&self, f: Function<'a, 'ast>, name: &str, depth: u8) -> bool {
        match self.types.get(classify::type_name_leaf(name)) {
            Some(Some(decl)) => parts(decl).any(|t| self.uncopyable(f, t, depth + 1)),
            // declared twice, or imported from another module of the program: not known here
            Some(None) => false,
            None if is_program_import(f, name) => false,
            None => {
                classify::is_std_non_auto_debug_clone_type(name)
                    || self.registry.runtime_type_is_non_clone(name)
            }
        }
    }

    fn moved_whole(&self, f: Function<'a, 'ast>, ty: &Type, depth: u8) -> bool {
        let inside = |t: &Type| self.moved_whole(f, t, depth + 1);
        match ty {
            _ if depth > DEPTH => false,
            Type::String | Type::Vec(_) => true,
            Type::Option(t) | Type::Array(t, _) => inside(t),
            Type::Result(a, b) => inside(a) || inside(b),
            Type::Tuple(ts) => ts.iter().any(inside),
            Type::Custom(name) | Type::Parameterized(name, _) => {
                match self.types.get(classify::type_name_leaf(name)) {
                    Some(Some(decl)) => parts(decl).any(inside),
                    Some(None) => false,
                    None if is_program_import(f, name) => false,
                    None => {
                        type_is_owned_string(ty)
                            || is_element_container(name)
                            || is_map_container(name)
                            || self.uncopyable(f, ty, depth)
                    }
                }
            }
            _ => self.uncopyable(f, ty, depth),
        }
    }
}

fn declare<T>(names: &mut ByName<'_, T>, name: String, value: T) {
    names
        .entry(name)
        .and_modify(|v| *v = None)
        .or_insert(Some(value));
}

fn declare_types<'a, 'ast>(items: &'a [Item<'ast>], out: &mut ByName<'a, Declared<'a, 'ast>>) {
    for item in items {
        match item {
            Item::Struct { decl, .. } => declare(out, decl.name.clone(), Declared::Struct(decl)),
            Item::Enum { decl, .. } => declare(out, decl.name.clone(), Declared::Enum(decl)),
            Item::Mod { items, .. } => declare_types(items, out),
            _ => {}
        }
    }
}

fn qualified(module: &[String], name: &str) -> String {
    match module {
        [] => name.to_string(),
        _ => format!("{}::{name}", module.join("::")),
    }
}

/// The types of the values a struct or an enum holds.
fn parts<'d>(decl: &'d Declared<'_, '_>) -> Box<dyn Iterator<Item = &'d Type> + 'd> {
    match decl {
        Declared::Struct(s) => Box::new(
            s.fields
                .iter()
                .map(|x| &x.field_type)
                .chain(s.tuple_fields.iter().flatten()),
        ),
        Declared::Enum(e) => Box::new(e.variants.iter().flat_map(
            |v| -> Box<dyn Iterator<Item = &'d Type> + 'd> {
                match &v.data {
                    EnumVariantData::Unit => Box::new(std::iter::empty()),
                    EnumVariantData::Tuple(ts) => Box::new(ts.iter()),
                    EnumVariantData::Struct(fs) => Box::new(fs.iter().map(|(_, t)| t)),
                }
            },
        )),
    }
}

/// The file imports `name` from a module of the program or a dependency, not from std.
fn is_program_import(f: Function<'_, '_>, name: &str) -> bool {
    let first = name.split("::").next().unwrap_or(name);
    f.analyzed
        .imported_paths
        .get(first)
        .is_some_and(|p| !p.starts_with("std::"))
}
