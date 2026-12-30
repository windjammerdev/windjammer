//! What a type written in emitted Rust is, decided the way rustc decides it: by the file's own declarations and
//! imports, then by the Rust types `std/rust_core.wji` declares (`@rustc(path = ..)`). A program's own `struct Box` is
//! that struct, not the pointer. A name neither declares (a type parameter, a type of another module) is
//! [`EmittedType::Unknown`], and nothing is reported about a value of it.

use crate::intrinsics::Intrinsic;
use crate::parser::ast::decorator_kind::DerivableTrait;
use crate::parser::Type;
use crate::stdlib_surface::lowering::CoreType;
use crate::stdlib_surface::rust_types::{Copying, RustType, RustTypes};
use crate::typing::core_surface::{surface_type_name, CoreSurface};
use quote::ToTokens;
use std::collections::{HashMap, HashSet};

/// A type of the emitted file.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum EmittedType {
    /// A struct or enum this file declares, or `self` in an `impl` of a type of another module.
    Declared(String),
    /// A Rust type `std/rust_core.wji` declares, with its type arguments.
    Std(&'static RustType, Vec<EmittedType>),
    /// `&T` / `&mut T`.
    Ref(Box<EmittedType>),
    /// A number, `bool` or `char`.
    Primitive,
    #[default]
    Unknown,
}

impl EmittedType {
    /// The type behind any references (what a method call looks its method up on).
    fn peeled(&self) -> &EmittedType {
        match self {
            EmittedType::Ref(t) => t.peeled(),
            t => t,
        }
    }

    /// The name of the type when this file declares it.
    pub fn declared(&self) -> Option<&str> {
        match self {
            EmittedType::Declared(n) => Some(n),
            _ => None,
        }
    }
}

/// What the names of one emitted file mean, and the declarations its types are read from.
#[derive(Debug, Clone)]
pub struct FileTypes {
    rust: &'static RustTypes,
    core: &'static CoreSurface,
    /// Structs and enums the file declares.
    declared: HashSet<String>,
    /// Other type names it declares (aliases, traits, unions): not the std type of that name either.
    other_names: HashSet<String>,
    /// `use a::b::C [as D]`: the name to the full path.
    imports: HashMap<String, String>,
    /// `use a::b::*`: the module paths.
    globs: Vec<String>,
    /// Methods of the file's impls, by type.
    methods: HashSet<(String, String)>,
    /// Methods of the file's traits: a value of any type may have one.
    trait_methods: HashSet<String>,
    /// Types that derive or implement `Copy`.
    pub copy_types: HashSet<String>,
    /// Field types of the structs: type -> field -> type.
    pub struct_fields: HashMap<String, HashMap<String, EmittedType>>,
}

impl FileTypes {
    pub fn of(file: &syn::File) -> Self {
        let mut t = FileTypes {
            rust: crate::ir::stdlib_tables::shared_rust_types(),
            core: crate::ir::stdlib_tables::shared_core_surface(),
            declared: HashSet::new(),
            other_names: HashSet::new(),
            imports: HashMap::new(),
            globs: Vec::new(),
            methods: HashSet::new(),
            trait_methods: HashSet::new(),
            copy_types: HashSet::new(),
            struct_fields: HashMap::new(),
        };
        for item in &file.items {
            t.collect(item);
        }
        for item in &file.items {
            if let syn::Item::Struct(st) = item {
                let generics = type_parameters(&st.generics);
                let fields = st
                    .fields
                    .iter()
                    .filter_map(|f| {
                        Some((f.ident.as_ref()?.to_string(), t.resolve(&f.ty, &generics)))
                    })
                    .collect();
                t.struct_fields.insert(st.ident.to_string(), fields);
            }
        }
        t
    }

    fn collect(&mut self, item: &syn::Item) {
        match item {
            syn::Item::Struct(syn::ItemStruct { attrs, ident, .. })
            | syn::Item::Enum(syn::ItemEnum { attrs, ident, .. }) => {
                self.declared.insert(ident.to_string());
                if DerivableTrait::Copy.listed_in(&derives(attrs)) {
                    self.copy_types.insert(ident.to_string());
                }
            }
            syn::Item::Type(syn::ItemType { ident, .. })
            | syn::Item::Union(syn::ItemUnion { ident, .. }) => {
                self.other_names.insert(ident.to_string());
            }
            syn::Item::Trait(tr) => {
                self.other_names.insert(tr.ident.to_string());
                self.trait_methods
                    .extend(tr.items.iter().filter_map(|i| match i {
                        syn::TraitItem::Fn(f) => Some(f.sig.ident.to_string()),
                        _ => None,
                    }));
            }
            syn::Item::Impl(imp) => {
                let ty = impl_type_name(imp);
                if imp
                    .trait_
                    .as_ref()
                    .is_some_and(|(_, path, _)| path.is_ident(DerivableTrait::Copy.name()))
                {
                    self.copy_types.insert(ty.clone());
                }
                for i in &imp.items {
                    if let syn::ImplItem::Fn(f) = i {
                        self.methods.insert((ty.clone(), f.sig.ident.to_string()));
                    }
                }
            }
            syn::Item::Use(u) => self.collect_use(&u.tree, &mut Vec::new()),
            _ => {}
        }
    }

    fn collect_use(&mut self, tree: &syn::UseTree, prefix: &mut Vec<String>) {
        match tree {
            syn::UseTree::Path(p) => {
                prefix.push(p.ident.to_string());
                self.collect_use(&p.tree, prefix);
                prefix.pop();
            }
            // `use a::b::{self}` imports `a::b` as `b`
            syn::UseTree::Name(n) if n.ident == "self" => {
                if let Some(last) = prefix.last() {
                    self.imports.insert(last.clone(), prefix.join("::"));
                }
            }
            syn::UseTree::Name(n) => {
                self.imports
                    .insert(n.ident.to_string(), join(prefix, &n.ident));
            }
            syn::UseTree::Rename(r) => {
                self.imports
                    .insert(r.rename.to_string(), join(prefix, &r.ident));
            }
            syn::UseTree::Glob(_) => self.globs.push(prefix.join("::")),
            syn::UseTree::Group(g) => g.items.iter().for_each(|t| self.collect_use(t, prefix)),
        }
    }

    /// The type `ty` spells here; `generics` are the type parameters in scope.
    pub fn resolve(&self, ty: &syn::Type, generics: &HashSet<String>) -> EmittedType {
        match ty {
            syn::Type::Reference(r) => EmittedType::Ref(Box::new(self.resolve(&r.elem, generics))),
            syn::Type::Paren(p) => self.resolve(&p.elem, generics),
            syn::Type::Group(g) => self.resolve(&g.elem, generics),
            syn::Type::Path(p) if p.qself.is_none() => {
                self.resolve_path(p.path.segments.iter(), generics)
            }
            _ => EmittedType::Unknown,
        }
    }

    fn resolve_path<'p>(
        &self,
        segments: impl Iterator<Item = &'p syn::PathSegment>,
        generics: &HashSet<String>,
    ) -> EmittedType {
        let segments: Vec<&syn::PathSegment> = segments.collect();
        let Some((first, last)) = segments.first().zip(segments.last()) else {
            return EmittedType::Unknown;
        };
        let name = first.ident.to_string();
        let args = || {
            type_arguments(last)
                .map(|t| self.resolve(t, generics))
                .collect()
        };
        if segments.len() > 1 {
            // a module or type imported by its last name, else the path as written
            let head = self.imports.get(&name).cloned().unwrap_or(name);
            let path = segments[1..]
                .iter()
                .fold(head, |p, s| format!("{p}::{}", s.ident));
            return self
                .rust
                .at_path(&path)
                .map_or(EmittedType::Unknown, |t| EmittedType::Std(t, args()));
        }
        if generics.contains(&name) || self.other_names.contains(&name) {
            return EmittedType::Unknown;
        }
        if self.declared.contains(&name) {
            return EmittedType::Declared(name);
        }
        if let Some(path) = self.imports.get(&name) {
            return self
                .rust
                .at_path(path)
                .map_or(EmittedType::Unknown, |t| EmittedType::Std(t, args()));
        }
        if let Some(t) = self
            .globs
            .iter()
            .find_map(|g| self.rust.at_path(&format!("{g}::{name}")))
        {
            return EmittedType::Std(t, args());
        }
        // a `*` import of another module of the program wins over Rust's prelude, and what it brings is not in this file;
        // Rust's library and the runtime bring in no type under a prelude name
        if let Some(t) = self
            .rust
            .in_prelude(&name)
            .filter(|_| self.globs.iter().all(|g| self.rust.declares_crate_of(g)))
        {
            return EmittedType::Std(t, args());
        }
        if let Some(t) = self.rust.lent_as(&name) {
            return EmittedType::Std(t, Vec::new());
        }
        if crate::type_classification::is_copy_primitive(&name) {
            return EmittedType::Primitive;
        }
        EmittedType::Unknown
    }

    /// Does using a value of `t` by value move it? Only for a type declared here or in `std/rust_core.wji`: a type
    /// parameter or a type of another module may be `Copy`.
    pub fn moves(&self, t: &EmittedType) -> bool {
        match t {
            EmittedType::Declared(n) => {
                self.struct_fields.contains_key(n) && !self.copy_types.contains(n)
            }
            EmittedType::Std(t, args) => match t.copying {
                Copying::Never => true,
                Copying::Always => false,
                Copying::Arguments => args.iter().any(|a| self.moves(a)),
            },
            EmittedType::Ref(_) | EmittedType::Primitive | EmittedType::Unknown => false,
        }
    }

    /// The type of `e` when declarations give it; `var` answers for the variables in scope.
    pub fn of_expr(
        &self,
        e: &syn::Expr,
        generics: &HashSet<String>,
        var: &dyn Fn(&str) -> EmittedType,
    ) -> EmittedType {
        match e {
            syn::Expr::Paren(p) => self.of_expr(&p.expr, generics, var),
            syn::Expr::Reference(r) => {
                EmittedType::Ref(Box::new(self.of_expr(&r.expr, generics, var)))
            }
            syn::Expr::Path(p) if p.path.segments.len() == 1 => {
                var(&p.path.segments[0].ident.to_string())
            }
            syn::Expr::Struct(s) => self.resolve_path(s.path.segments.iter(), generics),
            syn::Expr::Lit(l) => match &l.lit {
                syn::Lit::Str(_) => EmittedType::Ref(Box::new(self.text())),
                syn::Lit::Int(_)
                | syn::Lit::Float(_)
                | syn::Lit::Bool(_)
                | syn::Lit::Char(_)
                | syn::Lit::Byte(_) => EmittedType::Primitive,
                _ => EmittedType::Unknown,
            },
            syn::Expr::Macro(m) => match m
                .mac
                .path
                .get_ident()
                .and_then(|n| Intrinsic::from_macro_name(&n.to_string()))
            {
                Some(Intrinsic::Format) => self.text(),
                Some(Intrinsic::Vec) => {
                    self.surface(CoreType::Vec.trait_name(), vec![EmittedType::Unknown])
                }
                _ => EmittedType::Unknown,
            },
            syn::Expr::Field(f) => match (self.of_expr(&f.base, generics, var).peeled(), &f.member)
            {
                (EmittedType::Declared(n), syn::Member::Named(field)) => self
                    .struct_fields
                    .get(n)
                    .and_then(|fs| fs.get(&field.to_string()))
                    .cloned()
                    .unwrap_or_default(),
                _ => EmittedType::Unknown,
            },
            syn::Expr::MethodCall(m) => self.method_result(
                &self.of_expr(&m.receiver, generics, var),
                &m.method.to_string(),
            ),
            syn::Expr::Call(c) => match &*c.func {
                syn::Expr::Path(p) if p.qself.is_none() && p.path.segments.len() > 1 => {
                    let owner = p.path.segments.len() - 1;
                    let function = p.path.segments[owner].ident.to_string();
                    match self.resolve_path(p.path.segments.iter().take(owner), generics) {
                        EmittedType::Std(t, args) => {
                            self.declared_result(&t.declared_by, &function, args)
                        }
                        _ => EmittedType::Unknown,
                    }
                }
                _ => EmittedType::Unknown,
            },
            _ => EmittedType::Unknown,
        }
    }

    /// The type of `receiver.method(..)`.
    fn method_result(&self, receiver: &EmittedType, method: &str) -> EmittedType {
        match receiver.peeled() {
            EmittedType::Std(t, args) if self.core.has(&t.declared_by, method) => {
                self.declared_result(&t.declared_by, method, args.clone())
            }
            known if self.is_std_method_of(known, method) => self.general_result(method),
            _ => EmittedType::Unknown,
        }
    }

    /// `receiver.method()` makes owned text of the value (`to_string`): a method every value has (`trait Any`), declared to
    /// give a `String`, and not one the program gives the receiver.
    pub fn makes_text(&self, receiver: &EmittedType, method: &str) -> bool {
        self.is_std_method_of(receiver.peeled(), method)
            && self.general_result(method) == self.text()
    }

    /// The type of `receiver` is known and the program gives it no method of this name, so a call reaches the std one.
    fn is_std_method_of(&self, receiver: &EmittedType, method: &str) -> bool {
        let known = !matches!(receiver, EmittedType::Unknown);
        let own = receiver
            .declared()
            .is_some_and(|n| self.methods.contains(&(n.to_string(), method.to_string())));
        known && !own && !self.trait_methods.contains(method)
    }

    /// The result of a method every value has.
    fn general_result(&self, method: &str) -> EmittedType {
        self.declared_result(CoreType::Any.trait_name(), method, Vec::new())
    }

    /// The declared result of `trait_name::name` in `std/rust_core.wji`, with the type's parameters replaced by `args`.
    fn declared_result(&self, trait_name: &str, name: &str, args: Vec<EmittedType>) -> EmittedType {
        let Some((generics, _, _, Some(result))) = self
            .core
            .declared_static(trait_name, name)
            .or_else(|| self.core.declared(trait_name, name))
        else {
            return EmittedType::Unknown;
        };
        self.of_declaration(&result, &generics, &args)
    }

    fn of_declaration(&self, t: &Type, generics: &[String], args: &[EmittedType]) -> EmittedType {
        let of = |t: &Type| self.of_declaration(t, generics, args);
        let arguments = match t {
            Type::Reference(inner) | Type::MutableReference(inner) => {
                return EmittedType::Ref(Box::new(of(inner)))
            }
            Type::Generic(n) | Type::Custom(n) if generics.contains(n) => {
                return generics
                    .iter()
                    .position(|g| g == n)
                    .and_then(|i| args.get(i))
                    .cloned()
                    .unwrap_or_default();
            }
            Type::Vec(a) | Type::Option(a) => vec![of(a)],
            Type::Result(a, b) => vec![of(a), of(b)],
            Type::Parameterized(_, xs) => xs.iter().map(of).collect(),
            _ => Vec::new(),
        };
        surface_type_name(t).map_or(EmittedType::Unknown, |name| self.surface(name, arguments))
    }

    fn surface(&self, trait_name: &str, args: Vec<EmittedType>) -> EmittedType {
        self.rust
            .declared_by(trait_name)
            .map_or(EmittedType::Unknown, |t| EmittedType::Std(t, args))
    }

    fn text(&self) -> EmittedType {
        self.surface(CoreType::String.trait_name(), Vec::new())
    }
}

/// The type parameters `generics` declares.
pub fn type_parameters(generics: &syn::Generics) -> HashSet<String> {
    generics
        .type_params()
        .map(|p| p.ident.to_string())
        .collect()
}

/// The type an `impl` is for as it is written, without generics.
pub fn impl_type_name(imp: &syn::ItemImpl) -> String {
    let ty = imp.self_ty.to_token_stream().to_string().replace(' ', "");
    ty.split('<').next().unwrap_or(&ty).to_string()
}

fn type_arguments(segment: &syn::PathSegment) -> impl Iterator<Item = &syn::Type> {
    let args = match &segment.arguments {
        syn::PathArguments::AngleBracketed(a) => Some(&a.args),
        _ => None,
    };
    args.into_iter().flatten().filter_map(|a| match a {
        syn::GenericArgument::Type(t) => Some(t),
        _ => None,
    })
}

/// The traits the `#[derive(..)]` attributes name.
fn derives(attrs: &[syn::Attribute]) -> Vec<String> {
    let mut out = Vec::new();
    for a in attrs.iter().filter(|a| {
        a.path()
            .is_ident(crate::parser::DecoratorKind::Derive.name())
    }) {
        // a derive the generator wrote always parses; one that does not names no trait
        let _ = a.parse_nested_meta(|m| {
            out.extend(m.path.get_ident().map(|i| i.to_string()));
            Ok(())
        });
    }
    out
}

fn join(prefix: &[String], name: &syn::Ident) -> String {
    prefix
        .iter()
        .map(String::as_str)
        .chain([name.to_string().as_str()])
        .collect::<Vec<_>>()
        .join("::")
}
