//! Constant or enum variant: what a bare name written as a pattern stands for (`match n { EMPTY => .. }` beside an unrelated
//! `enum Slot { EMPTY, Full }`). The declarations decide, through the one resolver (`resolve::Lookups::constant_named`):
//! a constant in scope is a constant, and only a name that is none can be an enum's variant. Where both are possible the
//! type of the matched value tells them apart: `EMPTY: int` is no value of `Slot`, so a `Slot` is matched with the variant.

use super::own_names::TakenOver;
use super::CodeGenerator;
use crate::parser::{Item, Program, Type};
use crate::resolve::{
    collect_scopes, expand_use, Binding, Collected, Lookups, NamedConstant, ParsedFile,
};
use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet};

/// The constants of one file that an enum variant shares its name with: inline module path (empty for the file itself) ->
/// name -> the enum the constant is a value of, if its type is one.
pub(crate) type FileConstants = BTreeMap<Vec<String>, BTreeMap<String, Option<String>>>;

/// The files of one build, asked for the constants in scope of each. The scopes are collected on the first name that needs
/// them: a package whose constants and variants have no name in common never pays for them.
pub(crate) struct PackageConstants<'a> {
    files: Vec<ParsedFile<'a>>,
    scopes: OnceCell<Collected<'a>>,
    /// The names that can stand for a constant somewhere in the package: those declared `const`, and those a `use` binds
    /// to one or to something outside of the package.
    constants: BTreeSet<String>,
    /// The names of the package's own enum variants.
    variants: BTreeSet<&'a str>,
    /// The always-available names some file declares, imports or may import (`own_names.rs`).
    taken_over: TakenOver,
}

fn walk_items<'p>(
    items: &'p [Item<'p>],
    path: &mut Vec<String>,
    visit: &mut impl FnMut(&[String], &'p Item<'p>),
) {
    for item in items {
        visit(path, item);
        if let Item::Mod { name, items, .. } = item {
            path.push(name.clone());
            walk_items(items, path, visit);
            path.pop();
        }
    }
}

/// The module paths of a file: its own (empty) and those of its inline modules that have items.
pub(super) fn inline_modules(program: &Program<'_>) -> Vec<Vec<String>> {
    let mut inline = vec![Vec::new()];
    walk_items(&program.items, &mut Vec::new(), &mut |path, item| {
        if let Item::Mod { name, items, .. } = item {
            if !items.is_empty() {
                inline.push([path, std::slice::from_ref(name)].concat());
            }
        }
    });
    inline
}

impl<'a> PackageConstants<'a> {
    /// `files` are the module path, the source and the program of each file of the build; `is_std` tells std's own sources,
    /// which declare the always-available names and take none over, from the program's.
    pub(crate) fn new<'p: 'a>(
        files: impl Iterator<Item = (Vec<String>, &'a std::path::Path, &'a Program<'p>)>,
        is_std: impl Fn(&std::path::Path) -> bool,
    ) -> Self {
        let files: Vec<ParsedFile<'a>> = files
            .map(|(module, file, program)| ParsedFile::new(module, file.to_path_buf(), program))
            .collect();
        let (mut constants, mut variants) = (BTreeSet::<String>::new(), BTreeSet::new());
        let mut imports = Vec::new();
        let mut taken_over = TakenOver::default();
        for file in &files {
            let program: &'a Program<'a> = file.program;
            let own = !is_std(&file.file);
            walk_items(&program.items, &mut Vec::new(), &mut |_, item| {
                if own {
                    taken_over.note(item);
                }
                match item {
                    Item::Const { name, .. } => {
                        constants.insert(name.clone());
                    }
                    Item::Enum { decl, .. } => {
                        variants.extend(decl.variants.iter().map(|v| v.name.as_str()))
                    }
                    Item::Use { path, alias, .. } => {
                        imports.extend(expand_use(path, alias, false, &None))
                    }
                    _ => {}
                }
            });
        }
        // a renamed constant can be renamed again by the module that imports it
        loop {
            let known = constants.len();
            for import in &imports {
                let Binding::Named(name) = &import.binding else {
                    continue;
                };
                let (first, last) = (import.segments.first(), import.segments.last());
                let of_program =
                    first.is_some_and(|s| matches!(s.as_str(), "crate" | "self" | "super"));
                if !of_program || last.is_some_and(|target| constants.contains(target)) {
                    constants.insert(name.clone());
                }
            }
            if constants.len() == known {
                break;
            }
        }
        PackageConstants {
            files,
            scopes: OnceCell::new(),
            constants,
            variants,
            taken_over,
        }
    }

    pub(super) fn taken_over(&self) -> &TakenOver {
        &self.taken_over
    }

    pub(super) fn scopes(&self) -> &Collected<'a> {
        self.scopes.get_or_init(|| collect_scopes(&self.files))
    }
}

impl<'ast> CodeGenerator<'ast> {
    /// Record the constants in scope of the file at `module` whose name is also an enum variant's, one of the package or of
    /// what it depends on (the variants registered so far); and, from the same scopes, the always-available names the
    /// file has taken over.
    pub(crate) fn set_pattern_constants(
        &mut self,
        package: &PackageConstants<'_>,
        module: &[String],
        program: &Program<'_>,
    ) {
        self.set_own_names(package, module, program);
        let registered = self
            .enum_variant_types
            .keys()
            .filter_map(|k| k.rsplit_once("::"))
            .map(|(_, variant)| variant);
        let of_dependency = |name: &str| {
            self.numeric_inference
                .as_ref()
                .is_some_and(|n| n.names_external_crate_const(name))
        };
        let shared: BTreeSet<&str> = package
            .variants
            .iter()
            .copied()
            .chain(registered)
            .filter(|v| package.constants.contains(*v) || of_dependency(v))
            .collect();
        let mut found = FileConstants::new();
        if !shared.is_empty() {
            let scopes = Lookups::new(package.scopes());
            for path in inline_modules(program) {
                let Some(at) = scopes.module_at(&[module, path.as_slice()].concat()) else {
                    continue;
                };
                let constants: BTreeMap<String, Option<String>> = shared
                    .iter()
                    .filter_map(|name| {
                        let constant = scopes.constant_named(at, name)?;
                        Some((name.to_string(), self.constant_enum(constant)?))
                    })
                    .collect();
                found.insert(path, constants);
            }
        }
        self.idiom.pattern_constants = Some(found);
    }

    /// A file generated on its own (no package around it was given): the constants it declares and imports.
    pub(super) fn ensure_pattern_constants(&mut self, program: &Program<'_>) {
        if self.idiom.pattern_constants.is_none() {
            let file = self.current_wj_file.clone();
            let alone =
                PackageConstants::new([(Vec::new(), file.as_path(), program)].into_iter(), |_| {
                    false
                });
            self.set_pattern_constants(&alone, &[], program);
        }
    }

    /// The enum `constant` is a value of (`Some(None)`: of no enum). `None` when it is no constant after all: a name from
    /// outside of the program that is a variant there, or that a glob is not known to bring in.
    fn constant_enum(&self, constant: NamedConstant) -> Option<Option<String>> {
        match constant {
            NamedConstant::Declared { enum_name } => Some(enum_name),
            NamedConstant::Outside { path, by_name } => {
                let (head, name) = (path.first()?, path.last()?);
                let variant = path
                    .len()
                    .checked_sub(2)
                    .map(|owner| path[owner..].join("::"));
                if variant.is_some_and(|key| self.enum_variant_types.contains_key(&key)) {
                    return None;
                }
                let of_crate = self
                    .numeric_inference
                    .as_ref()
                    .and_then(|n| n.external_crate_const(head, name));
                (by_name || of_crate.is_some()).then(|| of_crate.and_then(type_name))
            }
        }
    }

    /// A `const` statement: from here to the end of its block, its name in a pattern is the constant.
    pub(super) fn note_body_constant(&mut self, name: &str, type_: &Type) {
        self.idiom
            .body_constants
            .push((name.to_string(), type_name(type_)));
    }

    /// Does `name`, written as a pattern for a value of type `matched` (when known), stand for a constant in scope?
    pub(super) fn pattern_names_constant(&self, name: &str, matched: Option<&Type>) -> bool {
        let of_body = self
            .idiom
            .body_constants
            .iter()
            .rev()
            .find(|(n, _)| n == name)
            .map(|(_, e)| e);
        let of_module = || {
            self.idiom
                .pattern_constants
                .as_ref()?
                .get(&self.current_module_path)?
                .get(name)
        };
        let Some(constant_enum) = of_body.or_else(of_module) else {
            return false;
        };
        match matched.and_then(|ty| self.enum_with_variant(name, ty)) {
            Some(matched_enum) => constant_enum.as_deref() == Some(matched_enum),
            None => true,
        }
    }

    /// The name of the enum type `ty` is, when that enum declares `variant`.
    pub(super) fn enum_with_variant<'t>(&self, variant: &str, ty: &'t Type) -> Option<&'t str> {
        let inner = match ty {
            Type::Reference(inner) | Type::MutableReference(inner) => inner.as_ref(),
            other => other,
        };
        let key = self.enum_pattern_registry_key(variant, inner)?;
        let (Type::Custom(name) | Type::Parameterized(name, _)) = inner else {
            return None;
        };
        let declared = self.enum_variant_types.contains_key(&key)
            || self.enum_variant_struct_fields.contains_key(&key);
        declared.then(|| name.rsplit("::").next().unwrap_or(name))
    }

    /// The declared type of the part of a `matched` value that sub-pattern `index` of the tuple pattern takes.
    pub(super) fn tuple_slot_type(matched: Option<&Type>, index: usize) -> Option<&Type> {
        match matched? {
            Type::Tuple(types) => types.get(index),
            Type::Reference(inner) | Type::MutableReference(inner) => {
                Self::tuple_slot_type(Some(inner), index)
            }
            _ => None,
        }
    }

    /// The declared type of payload `index` of `variant` (as written in the pattern) in a `matched` value.
    pub(super) fn payload_slot_type<'t>(
        &'t self,
        variant: &str,
        matched: Option<&'t Type>,
        index: usize,
    ) -> Option<&'t Type> {
        match (variant, matched) {
            (_, Some(Type::Reference(inner) | Type::MutableReference(inner))) => {
                self.payload_slot_type(variant, Some(inner), index)
            }
            ("Some", Some(Type::Option(some))) => Some(some),
            ("Ok", Some(Type::Result(ok, _))) => Some(ok),
            ("Err", Some(Type::Result(_, err))) => Some(err),
            ("Some" | "Ok" | "Err", _) => None,
            _ => {
                let key = matched.and_then(|ty| self.enum_pattern_registry_key(variant, ty));
                self.lookup_enum_variant_payload_types(key.as_deref().unwrap_or(variant))?
                    .get(index)
            }
        }
    }

    /// The declared type of `field` of the struct, or struct variant, that a pattern destructures by `name`.
    pub(super) fn field_slot_type<'t>(
        &'t self,
        name: &str,
        matched: Option<&'t Type>,
        field: &str,
    ) -> Option<&'t Type> {
        if let Some(ty) = self
            .struct_field_types
            .get(name)
            .and_then(|fields| fields.get(field))
        {
            return Some(ty);
        }
        let key = matched.and_then(|ty| self.enum_pattern_registry_key(name, ty));
        let fields = self
            .enum_variant_struct_fields
            .get(key.as_deref().unwrap_or(name))?;
        fields.iter().find(|(n, _)| n == field).map(|(_, ty)| ty)
    }
}

/// The name of a declared type, without its path: the enum a constant of that type is a value of, if it is one.
fn type_name(ty: &Type) -> Option<String> {
    let Type::Custom(name) = ty else { return None };
    name.rsplit("::").next().map(str::to_string)
}
