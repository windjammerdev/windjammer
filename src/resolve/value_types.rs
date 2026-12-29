//! The type of a value, as far as the declarations fix it: what a written type means in a module's scope, what a field, a
//! variant or a callee declares, and how the arguments of a call fix the callee's type parameters. `walk.rs` asks it for
//! every expression; [`Ty::Unknown`] is the answer wherever the declarations do not say.

use super::collect::Collected;
use super::def::{DefId, DefKind};
use super::lookup::Found;
use super::prelude::{constructor, is_prelude_type};
use super::res::{OpenTy, ReceiverTy};
use super::uses::{Binding, UseDecl};
use crate::parser::ast::core::{EnumVariantData, FunctionDecl, Parameter};
use crate::parser::ast::types::TypeParam;
use crate::parser::Type;
use std::collections::HashMap;

/// What std declares of its core types (`std/rust_core.wji`), asked by the receiver's type and the method: the resolver
/// has no list of its own.
pub trait CoreTypes {
    /// `receiver.method(..)`. A type parameter the receiver fixes is already replaced in the answer.
    fn method(&self, receiver: &Type, method: &str) -> Option<CoreFn>;
    /// The result of `value.method(..)` for a method that std gives the values of every type (`to_string`).
    fn result_for_any(&self, method: &str) -> Option<Type>;
    /// `type_name::function(..)` of a function without `self`.
    fn function(&self, type_name: &str, function: &str) -> Option<CoreFn>;
    /// The type a value of the pointer type `receiver` stands for (`T` of `Box<T>`): its methods are the pointer's too.
    fn pointee(&self, receiver: &Type) -> Option<Type>;
}

/// The signature of a function of a core type: the type parameters its call fixes, the parameters without `self`, the result.
#[derive(Debug, Clone, Default)]
pub struct CoreFn {
    pub generics: Vec<String>,
    pub params: Vec<Type>,
    pub ret: Option<Type>,
}

/// Nothing is known of the core types: a value of one has no known elements.
pub struct NoCoreTypes;

impl CoreTypes for NoCoreTypes {
    fn method(&self, _: &Type, _: &str) -> Option<CoreFn> {
        None
    }
    fn result_for_any(&self, _: &str) -> Option<Type> {
        None
    }
    fn function(&self, _: &str, _: &str) -> Option<CoreFn> {
        None
    }
    fn pointee(&self, _: &Type) -> Option<Type> {
        None
    }
}

/// `value.clone()`, std's `Clone::clone(&self) -> Self` for every type that declares no `clone` of its own.
const CLONE: &str = "clone";

/// A trait that bounds a type: its definition when this program has it, and its name.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct TraitRef {
    pub(super) def: Option<DefId>,
    name: String,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) enum Ty {
    /// A struct or enum of the program with its type arguments.
    Def(DefId, Vec<Ty>),
    /// A type of the language or of std. The type arguments stand beside it: the `i`th is written [`hole`]`(i)` in the type.
    Core(Type, Vec<Ty>),
    Tuple(Vec<Ty>),
    /// A closure or a function value: what it takes and gives.
    Callable(Vec<Ty>, Box<Ty>),
    /// A value of which the traits it has are known: a type parameter's, a trait object's, `self` in a default method.
    Bounds(Vec<TraitRef>),
    /// Fixed by a declaration outside the program.
    Open(OpenTy),
    /// Not a value: the function, type or module that a `use` in the body brings into scope.
    Item,
    Unknown,
}

fn hole(i: usize) -> Type {
    Type::Generic(format!("#{i}"))
}

impl Ty {
    pub(super) fn vec(element: Ty) -> Ty {
        Ty::Core(Type::Vec(Box::new(hole(0))), vec![element])
    }

    /// What `Some(x)`, `None`, `Ok(x)` or `Err(x)` builds from the value `x` of type `payload`.
    pub(super) fn constructed(name: &str, payload: Ty) -> Option<Ty> {
        let (is_result, slot) = constructor(name)?;
        let (head, count) = match is_result {
            true => (Type::Result(Box::new(hole(0)), Box::new(hole(1))), 2),
            false => (Type::Option(Box::new(hole(0))), 1),
        };
        let mut args = vec![Ty::Unknown; count];
        if let Some(slot) = slot {
            args[slot] = payload;
        }
        Some(Ty::Core(head, args))
    }

    /// The more precise of two answers about one value: what one side does not know, the other may.
    pub(super) fn or(self, other: Ty) -> Ty {
        let both = |a: Vec<Ty>, b: Vec<Ty>| a.into_iter().zip(b).map(|(a, b)| a.or(b)).collect();
        match (self, other) {
            (Ty::Unknown, other) => other,
            (Ty::Def(d, a), Ty::Def(e, b)) if d == e && a.is_empty() => Ty::Def(e, b),
            (Ty::Def(d, a), Ty::Def(e, b)) if d == e && a.len() == b.len() => {
                Ty::Def(d, both(a, b))
            }
            (Ty::Core(h, a), Ty::Core(k, b)) if h == k => Ty::Core(h, both(a, b)),
            (Ty::Tuple(a), Ty::Tuple(b)) if a.len() == b.len() => Ty::Tuple(both(a, b)),
            (known, _) => known,
        }
    }
}

/// What the names in a written type mean: the module it is written in (none for std's own signatures), the type `Self`
/// names, and the type parameters in scope.
#[derive(Debug, Clone)]
pub(super) struct Scope {
    module: Option<DefId>,
    this: Ty,
    params: HashMap<String, Ty>,
    /// `type` aliases followed so far (an alias of itself ends).
    aliases: usize,
}

/// What a pattern's variant holds.
pub(super) enum Held {
    /// The payloads with their field names (none in a tuple variant).
    Known(Vec<(String, Ty)>),
    /// What the variant at this path declares in another file.
    Declared(String),
}

impl Held {
    pub(super) fn placed(&self, i: usize) -> Ty {
        match self {
            Held::Known(held) => held.get(i).map_or(Ty::Unknown, |(_, t)| t.clone()),
            Held::Declared(path) => Ty::Open(OpenTy::VariantField(path.clone(), i.to_string())),
        }
    }

    pub(super) fn named(&self, field: &str) -> Ty {
        match self {
            Held::Known(held) => {
                let of_field = held.iter().find(|(n, _)| n == field);
                of_field.map_or(Ty::Unknown, |(_, t)| t.clone())
            }
            Held::Declared(path) => Ty::Open(OpenTy::VariantField(path.clone(), field.to_string())),
        }
    }
}

/// The declaration a call names, while the call's arguments fix its type parameters.
pub(super) struct Callee {
    scope: Scope,
    /// The type arguments of the impl's own target (`impl<T> Stack<T>`): `Self` is known once they are.
    target: Option<(DefId, Vec<Type>)>,
    params: Vec<(String, Type)>,
    ret: Option<Type>,
}

impl Callee {
    /// The declared type of argument `i`, or of the parameter `label` names.
    fn param(&self, i: usize, label: Option<&str>) -> Option<&Type> {
        let named = label.and_then(|l| self.params.iter().find(|(n, _)| n == l));
        named.or_else(|| self.params.get(i)).map(|(_, t)| t)
    }
}

fn open_params<'t>(params: impl IntoIterator<Item = &'t String>) -> HashMap<String, Ty> {
    params
        .into_iter()
        .map(|p| (p.clone(), Ty::Unknown))
        .collect()
}

fn declared_params(params: &[Parameter<'_>]) -> Vec<(String, Type)> {
    let written = params.iter().filter(|p| p.name != "self");
    written.map(|p| (p.name.clone(), p.type_.clone())).collect()
}

/// The parts of a written type that are types themselves.
fn parts(t: &Type) -> Vec<&Type> {
    match t {
        Type::Vec(e) | Type::Array(e, _) | Type::Option(e) => vec![e],
        Type::Result(t, e) => vec![t, e],
        Type::Parameterized(_, args) | Type::Tuple(args) => args.iter().collect(),
        _ => Vec::new(),
    }
}

/// `got` is a value for a parameter declared `declared`: it fixes the type parameters the declaration names.
fn fix(declared: &Type, got: &Ty, params: &mut HashMap<String, Ty>) {
    if let Type::Reference(t) | Type::MutableReference(t) = declared {
        return fix(t, got, params);
    }
    if let Type::Custom(n) | Type::Generic(n) = declared {
        if let Some(slot) = params.get_mut(n) {
            *slot = std::mem::replace(slot, Ty::Unknown).or(got.clone());
        }
        return;
    }
    match (declared, got) {
        (
            Type::FunctionPointer {
                params: ps,
                return_type: ret,
            }
            | Type::ClosureTrait {
                params: ps,
                return_type: ret,
                ..
            },
            Ty::Callable(takes, gives),
        ) => {
            ps.iter().zip(takes).for_each(|(p, t)| fix(p, t, params));
            if let Some(ret) = ret {
                fix(ret, gives, params);
            }
        }
        (_, Ty::Def(_, args) | Ty::Core(_, args) | Ty::Tuple(args)) => {
            parts(declared)
                .into_iter()
                .zip(args)
                .for_each(|(p, a)| fix(p, a, params));
        }
        _ => {}
    }
}

/// Types as the program's declarations say them; `core` answers for std's own.
pub(super) struct Types<'t, 'a> {
    pub(super) c: &'t Collected<'a>,
    pub(super) core: &'t dyn CoreTypes,
}

impl Types<'_, '_> {
    /// The scope of a body: its module, `Self`, and its type parameters with their bounds.
    pub(super) fn body_scope(
        &self,
        module: DefId,
        this: Option<Scope>,
        params: &[TypeParam],
        bounds: &[(String, Vec<String>)],
        generics: &[String],
    ) -> Scope {
        let mut scope = this.unwrap_or(Scope {
            module: Some(module),
            this: Ty::Unknown,
            params: HashMap::new(),
            aliases: 0,
        });
        for g in generics {
            let own = params
                .iter()
                .filter(|p| p.name == *g)
                .flat_map(|p| &p.bounds);
            let written = bounds.iter().filter(|(p, _)| p == g).flat_map(|(_, b)| b);
            let traits: Vec<TraitRef> = own
                .chain(written)
                .map(|b| self.trait_ref(module, b))
                .collect();
            let bounded = if traits.is_empty() {
                Ty::Unknown
            } else {
                Ty::Bounds(traits)
            };
            let slot = scope.params.entry(g.clone()).or_insert(Ty::Unknown);
            *slot = std::mem::replace(slot, Ty::Unknown).or(bounded);
        }
        scope
    }

    /// The scope inside impl `i`: `Self` is the type it is for.
    pub(super) fn impl_scope(&self, i: usize) -> Scope {
        let imp = &self.c.impls[i];
        let block = imp.block;
        let mut scope = self.body_scope(
            imp.module,
            None,
            &block.type_params,
            &block.where_clause,
            &imp.generics,
        );
        scope.this = self.impl_target(&scope, i);
        scope
    }

    /// The scope inside trait `t`: `self` has what the trait declares.
    pub(super) fn trait_scope(&self, t: DefId) -> Scope {
        let def = self.c.defs.get(t);
        let mut scope = self.body_scope(def.module, None, &[], &[], &[]);
        scope.this = Ty::Bounds(vec![TraitRef {
            def: Some(t),
            name: def.name.clone(),
        }]);
        scope
    }

    fn impl_target(&self, scope: &Scope, i: usize) -> Ty {
        let imp = &self.c.impls[i];
        let args = imp.block.target_type_args.iter();
        match imp.self_def {
            Some(d) => Ty::Def(d, args.map(|a| self.written(scope, a)).collect()),
            None => self.written(
                scope,
                &Type::Parameterized(imp.type_name.clone(), imp.block.target_type_args.clone()),
            ),
        }
    }

    fn trait_ref(&self, module: DefId, name: &str) -> TraitRef {
        let base = super::collect::base_type_name(name);
        let segs: Vec<String> = base.split("::").map(str::to_string).collect();
        let def = self
            .c
            .resolve_type_path(module, &segs)
            .into_iter()
            .find_map(|f| match f {
                Found::Def(d) if self.c.trait_decls.contains_key(&d) => Some(d),
                _ => None,
            });
        TraitRef {
            def,
            name: segs.last().cloned().unwrap_or_default(),
        }
    }

    /// The type `t` as written in `scope`.
    pub(super) fn written(&self, scope: &Scope, t: &Type) -> Ty {
        let of = |ts: &[&Type]| {
            ts.iter()
                .map(|t| self.written(scope, t))
                .collect::<Vec<Ty>>()
        };
        match t {
            Type::Reference(t) | Type::MutableReference(t) => self.written(scope, t),
            Type::Vec(e) => Ty::vec(self.written(scope, e)),
            Type::Array(e, n) => Ty::Core(Type::Array(Box::new(hole(0)), *n), of(&[e])),
            Type::Option(e) => Ty::Core(Type::Option(Box::new(hole(0))), of(&[e])),
            Type::Result(v, e) => Ty::Core(
                Type::Result(Box::new(hole(0)), Box::new(hole(1))),
                of(&[v, e]),
            ),
            Type::Tuple(ts) => Ty::Tuple(ts.iter().map(|t| self.written(scope, t)).collect()),
            Type::FunctionPointer {
                params,
                return_type,
            }
            | Type::ClosureTrait {
                params,
                return_type,
                ..
            } => {
                let gives = return_type
                    .as_ref()
                    .map_or(Ty::Unknown, |r| self.written(scope, r));
                Ty::Callable(
                    params.iter().map(|p| self.written(scope, p)).collect(),
                    Box::new(gives),
                )
            }
            Type::Int | Type::Int32 | Type::Uint | Type::Float | Type::Bool | Type::String => {
                Ty::Core(t.clone(), Vec::new())
            }
            Type::Parameterized(n, args) => self.named(scope, n, args),
            Type::Custom(n) => self.named(scope, n, &[]),
            Type::Generic(n) => scope.params.get(n).cloned().unwrap_or(Ty::Unknown),
            Type::TraitObject(n) | Type::ImplTrait(n) => match scope.module {
                Some(m) => Ty::Bounds(n.split('+').map(|b| self.trait_ref(m, b.trim())).collect()),
                None => Ty::Unknown,
            },
            Type::Infer | Type::Associated(..) | Type::RawPointer { .. } => Ty::Unknown,
        }
    }

    /// The path `segs` stands for when a `use` of `module` names its first segment. The resolver's own answer for a path
    /// outside the program ends at the first module it was not given.
    pub(super) fn imported(&self, module: DefId, segs: &[String]) -> Option<Vec<String>> {
        let (first, rest) = segs.split_first()?;
        let mut uses = self.c.modules.get(&module)?.uses.iter();
        let named = |u: &&UseDecl| u.binding == Binding::Named(first.clone());
        let path = uses.rfind(named)?.segments.iter();
        Some(path.chain(rest).cloned().collect())
    }

    pub(super) fn named(&self, scope: &Scope, name: &str, args: &[Type]) -> Ty {
        if name == "Self" {
            return scope.this.clone();
        }
        if let Some(t) = scope.params.get(name) {
            return t.clone();
        }
        let given = || {
            args.iter()
                .map(|a| self.written(scope, a))
                .collect::<Vec<Ty>>()
        };
        let core = |name: &str| {
            let head = match args.is_empty() {
                true => Type::Custom(name.to_string()),
                false => Type::Parameterized(name.to_string(), (0..args.len()).map(hole).collect()),
            };
            Ty::Core(head, given())
        };
        let Some(module) = scope.module else {
            return core(name); // std's own signatures name std's types
        };
        let segs: Vec<String> = name.split("::").map(str::to_string).collect();
        match self.c.resolve_type_path(module, &segs).as_slice() {
            [Found::Def(d)] => match self.c.defs.get(*d).kind {
                DefKind::Struct | DefKind::Enum => Ty::Def(*d, given()),
                DefKind::Trait => Ty::Bounds(vec![TraitRef {
                    def: Some(*d),
                    name: self.c.defs.get(*d).name.clone(),
                }]),
                DefKind::TypeAlias if scope.aliases < 16 => match self.c.alias_types.get(d) {
                    Some(target) => {
                        let module = Some(self.c.defs.get(*d).module);
                        self.written(
                            &Scope {
                                module,
                                this: Ty::Unknown,
                                params: HashMap::new(),
                                aliases: scope.aliases + 1,
                            },
                            target,
                        )
                    }
                    None => Ty::Unknown,
                },
                _ => Ty::Unknown,
            },
            [Found::External(path)] if path.len() > 1 => {
                let written = self.imported(module, &segs).unwrap_or(segs);
                match written.last() {
                    // the module stays: `std::sync::mpsc::Receiver` is not the `Receiver` of `std::sync`
                    Some(_) if path[0] == "std" => core(&written.join("::")),
                    Some(leaf) => Ty::Open(OpenTy::Named(leaf.clone())),
                    None => Ty::Unknown,
                }
            }
            // a lone name: the prelude's, else a type parameter of the function that declares it or an undeclared type
            _ if segs.len() == 1 && is_prelude_type(name) => core(name),
            _ => Ty::Unknown,
        }
    }

    /// The scope of the declaration of struct or enum `d` for a value whose type arguments are `args`.
    fn declaration_scope(&self, d: DefId, args: &[Ty]) -> Scope {
        let params = match (self.c.struct_decls.get(&d), self.c.enum_decls.get(&d)) {
            (Some(s), _) => s.type_params.as_slice(),
            (_, Some(e)) => e.type_params.as_slice(),
            _ => &[],
        };
        let given = |i: usize| args.get(i).cloned().unwrap_or(Ty::Unknown);
        Scope {
            module: Some(self.c.defs.get(d).module),
            this: Ty::Def(d, args.to_vec()),
            params: params
                .iter()
                .enumerate()
                .map(|(i, p)| (p.name.clone(), given(i)))
                .collect(),
            aliases: 0,
        }
    }

    /// The type of `value.field` (`value.0` of a tuple).
    pub(super) fn field(&self, value: &Ty, field: &str) -> Ty {
        let index = field.parse::<usize>().ok();
        match &self.pointed_at(value) {
            Ty::Def(d, args) => {
                let Some(decl) = self.c.struct_decls.get(d) else {
                    return Ty::Unknown;
                };
                let named = decl
                    .fields
                    .iter()
                    .find(|f| f.name == *field)
                    .map(|f| &f.field_type);
                let placed = || decl.tuple_fields.as_ref()?.get(index?);
                match named.or_else(placed) {
                    Some(t) => self.written(&self.declaration_scope(*d, args), t),
                    None => Ty::Unknown,
                }
            }
            Ty::Tuple(ts) => index
                .and_then(|i| ts.get(i))
                .cloned()
                .unwrap_or(Ty::Unknown),
            Ty::Open(o) => Ty::Open(OpenTy::Field(Box::new(o.clone()), field.to_string())),
            _ => Ty::Unknown,
        }
    }

    /// What `name` of `Name(..)` in a pattern holds, matched against a value of type `value` (`Some(x)` holds what the
    /// option holds, `Shape::Circle(c)` what the enum's variant declares).
    pub(super) fn payload(&self, scope: &Scope, value: &Ty, name: &str) -> Held {
        match value {
            Ty::Core(_, args) => {
                let slot = constructor(name).and_then(|(_, slot)| slot);
                let held = slot.and_then(|i| args.get(i));
                Held::Known(
                    held.map(|t| (String::new(), t.clone()))
                        .into_iter()
                        .collect(),
                )
            }
            Ty::Open(o) if constructor(name).is_some_and(|(_, slot)| slot == Some(0)) => {
                let held = Ty::Open(OpenTy::Payload(Box::new(o.clone())));
                Held::Known(vec![(String::new(), held)])
            }
            Ty::Def(d, args) => {
                let leaf = name.rsplit("::").next().unwrap_or(name);
                let scope = self.declaration_scope(*d, args);
                let declared = self.variant_payload(*d, leaf);
                let written = |(n, t): &(String, Type)| (n.clone(), self.written(&scope, t));
                Held::Known(declared.iter().map(written).collect())
            }
            // the pattern names the enum, whatever the value is
            _ => match name.rsplit_once("::") {
                Some((owner, leaf)) => match self.named(scope, owner, &[]) {
                    Ty::Open(OpenTy::Named(owner)) => Held::Declared(format!("{owner}::{leaf}")),
                    of @ Ty::Def(..) => self.payload(scope, &of, name),
                    _ => Held::Known(Vec::new()),
                },
                None => Held::Known(Vec::new()),
            },
        }
    }

    fn variant_payload(&self, d: DefId, leaf: &str) -> Vec<(String, Type)> {
        let decl = self.c.enum_decls.get(&d);
        match decl
            .and_then(|e| e.variants.iter().find(|v| v.name == *leaf))
            .map(|v| &v.data)
        {
            Some(EnumVariantData::Tuple(ts)) => {
                ts.iter().map(|t| (String::new(), t.clone())).collect()
            }
            Some(EnumVariantData::Struct(fs)) => fs.clone(),
            _ => Vec::new(),
        }
    }

    /// An element of `value`: what `for x in value` binds.
    pub(super) fn iterated(&self, value: &Ty) -> Ty {
        match value {
            Ty::Open(o) => Ty::Open(OpenTy::Element(Box::new(o.clone()))),
            Ty::Core(..) => {
                let value = &self.pointed_at(value);
                let over = |by: &str| self.core_result(value, by);
                // `into_iter`, or `iter` of a type std declares only that for, gives an iterator; else the value is one
                match over("into_iter")
                    .or_else(|| over("iter"))
                    .as_ref()
                    .unwrap_or(value)
                {
                    Ty::Core(_, args) if args.len() == 1 => args[0].clone(),
                    _ => Ty::Unknown,
                }
            }
            _ => Ty::Unknown,
        }
    }

    /// `value[i]`: what `value.get(i)` holds.
    pub(super) fn indexed(&self, value: &Ty) -> Ty {
        match value {
            Ty::Open(o) => Ty::Open(OpenTy::Element(Box::new(o.clone()))),
            _ => self
                .core_result(value, "get")
                .map_or(Ty::Unknown, |held| self.unwrapped(&held)),
        }
    }

    /// `value?`
    pub(super) fn unwrapped(&self, value: &Ty) -> Ty {
        match value {
            Ty::Core(Type::Option(_) | Type::Result(..), args) => args[0].clone(),
            Ty::Open(o) => Ty::Open(OpenTy::Payload(Box::new(o.clone()))),
            _ => Ty::Unknown,
        }
    }

    fn core_result(&self, value: &Ty, method: &str) -> Option<Ty> {
        self.method(value, method).map(|callee| self.result(callee))
    }

    fn core_callee(&self, f: CoreFn, this: Ty, args: &[Ty]) -> Callee {
        let mut params = open_params(&f.generics);
        params.extend(
            args.iter()
                .enumerate()
                .map(|(i, t)| (format!("#{i}"), t.clone())),
        );
        Callee {
            scope: Scope {
                module: None,
                this,
                params,
                aliases: 0,
            },
            target: None,
            params: f.params.into_iter().map(|t| (String::new(), t)).collect(),
            ret: f.ret,
        }
    }

    /// What `value` points at, through every `Box`, `Rc` and `Arc` around it.
    fn pointed_at(&self, value: &Ty) -> Ty {
        match value {
            Ty::Core(head, args) => match self.core.pointee(head) {
                Some(t) => {
                    let params = args
                        .iter()
                        .enumerate()
                        .map(|(i, t)| (format!("#{i}"), t.clone()))
                        .collect();
                    let target = self.written(
                        &Scope {
                            module: None,
                            this: Ty::Unknown,
                            params,
                            aliases: 0,
                        },
                        &t,
                    );
                    self.pointed_at(&target)
                }
                None => value.clone(),
            },
            _ => value.clone(),
        }
    }

    /// The method `value.method(..)` names, by the declarations of the value's type.
    pub(super) fn method(&self, value: &Ty, method: &str) -> Option<Callee> {
        match value {
            Ty::Core(head, args) => match self.core.method(head, method) {
                Some(f) => Some(self.core_callee(f, value.clone(), args)),
                None => Some(self.pointed_at(value))
                    .filter(|t| t != value)
                    .and_then(|t| self.method(&t, method)),
            },
            Ty::Def(d, args) => self.program_method(*d, args, method),
            Ty::Bounds(traits) => {
                let t = self.declaring(traits, method, &mut Vec::new())?;
                self.trait_method(t.def?, value, method)
            }
            _ => None,
        }
    }

    /// The type of `value.method()` for a method that no declaration of `value`'s type gives.
    pub(super) fn undeclared_method(&self, value: Ty, method: &str) -> Ty {
        match value {
            value if method == CLONE => value,
            Ty::Open(o) => Ty::Open(OpenTy::Method(Box::new(o), method.to_string())),
            Ty::Unknown => Ty::Unknown,
            _ => match (self.core.result_for_any(method), value) {
                (Some(t), _) => Ty::Core(t, Vec::new()),
                // std's own signature may say (`string.as_bytes()`)
                (None, Ty::Core(t, args)) if args.is_empty() => {
                    let of = Box::new(OpenTy::Core(t));
                    Ty::Open(OpenTy::Method(of, method.to_string()))
                }
                (None, _) => Ty::Unknown,
            },
        }
    }

    /// The method of the type's impls (inherent first; one trait's otherwise) or a trait's default, with `Self` the type.
    fn program_method(&self, d: DefId, args: &[Ty], method: &str) -> Option<Callee> {
        let mut found: Vec<Callee> = Vec::new();
        for &i in self.c.impls_of.get(&d).into_iter().flatten() {
            let imp = &self.c.impls[i];
            let named = imp.fns.iter().find(|f| self.c.defs.get(**f).name == method);
            match (named, imp.trait_def) {
                (Some(f), of_trait) => {
                    let mut callee = self.impl_fn(*f, i)?;
                    let target = &imp.block.target_type_args;
                    target
                        .iter()
                        .zip(args)
                        .for_each(|(t, a)| fix(t, a, &mut callee.scope.params));
                    if of_trait.is_none() && imp.trait_name.is_none() {
                        return Some(callee); // an inherent method wins
                    }
                    found.push(callee);
                }
                (None, Some(t)) => {
                    found.extend(self.trait_method(t, &Ty::Def(d, args.to_vec()), method))
                }
                (None, None) => {}
            }
        }
        // two traits that declare one result agree on what the call gives
        let ret = found.first()?.ret.clone();
        found
            .iter()
            .all(|c| c.ret == ret)
            .then(|| found.swap_remove(0))
    }

    fn trait_method(&self, t: DefId, this: &Ty, method: &str) -> Option<Callee> {
        let decl = self.c.trait_decls.get(&t)?;
        let m = decl.methods.iter().find(|m| m.name == method)?;
        let own = m.type_params.iter().map(|p| &p.name);
        Some(Callee {
            scope: Scope {
                module: Some(self.c.defs.get(t).module),
                this: this.clone(),
                params: open_params(decl.generics.iter().chain(own)),
                aliases: 0,
            },
            target: None,
            params: declared_params(&m.parameters),
            ret: m.return_type.clone(),
        })
    }

    /// The trait among `traits` and the traits they require that declares `method`.
    fn declaring(
        &self,
        traits: &[TraitRef],
        method: &str,
        seen: &mut Vec<DefId>,
    ) -> Option<TraitRef> {
        for t in traits {
            let Some((d, decl)) = t.def.and_then(|d| Some((d, self.c.trait_decls.get(&d)?))) else {
                continue;
            };
            if seen.contains(&d) {
                continue;
            }
            seen.push(d);
            if decl.methods.iter().any(|m| m.name == method) {
                return Some(t.clone());
            }
            let module = self.c.defs.get(d).module;
            let required: Vec<TraitRef> = decl
                .supertraits
                .iter()
                .map(|s| self.trait_ref(module, s))
                .collect();
            if let Some(found) = self.declaring(&required, method, seen) {
                return Some(found);
            }
        }
        // a trait of another file is the one, when the traits seen here are not and no other can be
        match traits
            .iter()
            .filter(|t| t.def.is_none())
            .collect::<Vec<_>>()
            .as_slice()
        {
            [only] => Some((*only).clone()),
            _ => None,
        }
    }

    /// What a pass that links `value.method(..)` to a signature is told of the receiver.
    pub(super) fn receiver(&self, value: &Ty, method: &str) -> Option<ReceiverTy> {
        match value {
            Ty::Def(d, _) => Some(ReceiverTy::Def(*d)),
            Ty::Core(head, _) => match self.pointed_at(value) {
                t if t != *value && self.core.method(head, method).is_none() => {
                    self.receiver(&t, method)
                }
                _ => Some(ReceiverTy::Core(head.clone())),
            },
            Ty::Open(o) => Some(ReceiverTy::Open(o.clone())),
            Ty::Bounds(traits) => {
                let t = self.declaring(traits, method, &mut Vec::new())?;
                Some(match t.def {
                    Some(d) => ReceiverTy::Trait(d),
                    None => ReceiverTy::Open(OpenTy::Named(t.name)),
                })
            }
            Ty::Tuple(_) | Ty::Callable(..) | Ty::Item | Ty::Unknown => None,
        }
    }

    fn free_fn(&self, decl: &FunctionDecl<'_>, module: DefId) -> Callee {
        Callee {
            scope: Scope {
                module: Some(module),
                this: Ty::Unknown,
                params: open_params(decl.type_params.iter().map(|p| &p.name)),
                aliases: 0,
            },
            target: None,
            params: declared_params(&decl.parameters),
            ret: decl.return_type.clone(),
        }
    }

    fn impl_fn(&self, f: DefId, i: usize) -> Option<Callee> {
        let imp = &self.c.impls[i];
        let mut callee = self.free_fn(self.c.decls.get(&f)?, imp.module);
        callee.scope.params.extend(open_params(&imp.generics));
        callee.scope.this = self.impl_target(&callee.scope, i);
        callee.target = imp
            .self_def
            .map(|d| (d, imp.block.target_type_args.clone()));
        Some(callee)
    }

    /// The function, associated function, enum variant or tuple struct that a path call names.
    pub(super) fn function(&self, id: DefId) -> Option<Callee> {
        let def = self.c.defs.get(id);
        let built = |d: DefId, payload: Vec<(String, Type)>| {
            let scope = self.declaration_scope(d, &[]);
            Callee {
                target: Some((d, self.own_params(d))),
                scope,
                params: payload,
                ret: Some(Type::Custom("Self".into())),
            }
        };
        match def.kind {
            DefKind::Fn | DefKind::ExternFn => {
                Some(self.free_fn(self.c.decls.get(&id)?, def.module))
            }
            DefKind::AssocFn { owner } => self.impl_fn(id, self.impl_of(owner)?),
            // `Grid::set(g, c)`: the receiver is the first argument
            DefKind::Method { owner } => {
                let mut callee = self.impl_fn(id, self.impl_of(owner)?)?;
                callee
                    .params
                    .insert(0, ("self".into(), Type::Custom("Self".into())));
                Some(callee)
            }
            DefKind::Variant { owner } => {
                Some(built(owner, self.variant_payload(owner, &def.name)))
            }
            DefKind::Struct => {
                let fields = self.c.struct_decls.get(&id)?.tuple_fields.iter().flatten();
                Some(built(
                    id,
                    fields.map(|t| (String::new(), t.clone())).collect(),
                ))
            }
            _ => None,
        }
    }

    fn impl_of(&self, owner: DefId) -> Option<usize> {
        self.c.impls.iter().position(|i| i.def == owner)
    }

    /// The type parameters of struct or enum `d`, as types.
    fn own_params(&self, d: DefId) -> Vec<Type> {
        let params = match (self.c.struct_decls.get(&d), self.c.enum_decls.get(&d)) {
            (Some(s), _) => s.type_params.as_slice(),
            (_, Some(e)) => e.type_params.as_slice(),
            _ => &[],
        };
        params
            .iter()
            .map(|p| Type::Custom(p.name.clone()))
            .collect()
    }

    /// `Name { field: value, .. }` as a call: each field is a parameter.
    pub(super) fn literal(&self, scope: &Scope, name: &str) -> (Ty, Option<Callee>) {
        let ty = self.named(scope, name, &[]);
        // a variant with named fields is written like a struct (`Shape::Box { w: 1 }`)
        let segs: Vec<String> = name.split("::").map(str::to_string).collect();
        let id = match &ty {
            Ty::Def(d, _) => Some(*d),
            _ => scope
                .module
                .and_then(|m| match self.c.lookup_path_value(m, &segs).as_slice() {
                    [Found::Def(d)] => Some(*d),
                    _ => None,
                }),
        };
        let Some(id) = id else { return (ty, None) };
        let Some(mut callee) = self.function(id) else {
            return (ty, None);
        };
        if let Some(s) = self
            .c
            .struct_decls
            .get(&id)
            .filter(|s| s.tuple_fields.is_none())
        {
            callee.params = s
                .fields
                .iter()
                .map(|f| (f.name.clone(), f.field_type.clone()))
                .collect();
        }
        (ty, Some(callee))
    }

    /// `Vec::new(..)`: a function of one of std's core types, by the path it is called by.
    pub(super) fn core_function(&self, path: &str) -> Option<Callee> {
        let (owner, function) = path.rsplit_once("::")?;
        let owner = owner.rsplit("::").next().unwrap_or(owner);
        Some(self.core_callee(self.core.function(owner, function)?, Ty::Unknown, &[]))
    }

    /// What `Box::new(value)` (`Rc::new`, `Arc::new`) gives, by the path it is called by.
    pub(super) fn pointer_made_by(&self, path: &str, value: Ty) -> Option<Ty> {
        let owner = path.strip_suffix("::new")?;
        let owner = owner.rsplit("::").next().unwrap_or(owner);
        let pointer = Type::Parameterized(owner.to_string(), vec![hole(0)]);
        self.core.pointee(&pointer)?;
        Some(Ty::Core(pointer, vec![value]))
    }

    /// The type of the item `id` named as a value: a function, a constant, a variant without a payload.
    pub(super) fn item(&self, id: DefId) -> Ty {
        let def = self.c.defs.get(id);
        match def.kind {
            DefKind::Fn | DefKind::ExternFn => self.function(id).map_or(Ty::Unknown, |f| {
                let takes = f
                    .params
                    .iter()
                    .map(|(_, t)| self.written(&f.scope, t))
                    .collect();
                Ty::Callable(takes, Box::new(self.result(f)))
            }),
            DefKind::Variant { owner } => Ty::Def(owner, Vec::new()),
            DefKind::Const => match self.c.const_types.get(&id) {
                Some(t) => self.free_scope(def.module, t),
                None => Ty::Unknown,
            },
            _ => Ty::Unknown,
        }
    }

    /// `t` as an item of `module` outside any function writes it.
    fn free_scope(&self, module: DefId, t: &Type) -> Ty {
        self.written(
            &Scope {
                module: Some(module),
                this: Ty::Unknown,
                params: HashMap::new(),
                aliases: 0,
            },
            t,
        )
    }

    /// The type argument `i` (the parameter `label` names) is declared to have, as far as the arguments before it fix it.
    pub(super) fn expected(&self, callee: &Callee, i: usize, label: Option<&str>) -> Ty {
        callee
            .param(i, label)
            .map_or(Ty::Unknown, |t| self.written(&callee.scope, t))
    }

    /// Argument `i` has the type `got`.
    pub(super) fn given(&self, callee: &mut Callee, i: usize, label: Option<&str>, got: &Ty) {
        if let Some(t) = callee.param(i, label).cloned() {
            fix(&t, got, &mut callee.scope.params);
        }
    }

    /// The type of the call's value, once its arguments are known.
    pub(super) fn result(&self, mut callee: Callee) -> Ty {
        if let Some((d, args)) = callee.target.take() {
            callee.scope.this = Ty::Def(
                d,
                args.iter()
                    .map(|a| self.written(&callee.scope, a))
                    .collect(),
            );
        }
        callee
            .ret
            .as_ref()
            .map_or(Ty::Unknown, |r| self.written(&callee.scope, r))
    }

    /// `value` after a call of its method: an argument can fix what an empty container holds (`xs.push(row)`).
    pub(super) fn refined(&self, value: &Ty, callee: &Callee) -> Ty {
        let Ty::Core(head, args) = value else {
            return value.clone();
        };
        let learned = |i: usize| {
            callee
                .scope
                .params
                .get(&format!("#{i}"))
                .cloned()
                .unwrap_or(Ty::Unknown)
        };
        let args = args
            .iter()
            .enumerate()
            .map(|(i, a)| a.clone().or(learned(i)));
        Ty::Core(head.clone(), args.collect())
    }
}
