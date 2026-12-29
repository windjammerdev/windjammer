//! The program's own declarations as value types: what a field, a variant, a constant or a call of it has.

use super::operand_types::Found;
use super::signature::Signature;
use super::type_parameters::{open, Bindings};
use super::value_type::{opaque, Resolve, ValueType, Why};
use crate::parser::ast::core::{
    EnumVariantData, FunctionDecl, Item, Parameter, TraitDecl, TraitMethod,
};
use crate::parser::ast::types::TypeParam;
use crate::parser::{Program, Type};
use std::collections::{BTreeMap, BTreeSet};

/// The type parameter that stands for the implementing type in a trait's own declaration.
pub(super) const IMPLEMENTING: &str = "Self";

/// A trait with its type arguments, as a bound names it (`Into<string>`).
pub(super) type Bound = (String, Vec<ValueType>);
/// The traits each type parameter of a body must implement.
pub(super) type Bounds = BTreeMap<String, Vec<Bound>>;

/// A declared trait: its type parameters, the traits it requires, and its methods. `Self` is a type parameter in them.
#[derive(Debug, Clone, PartialEq)]
struct Trait {
    generics: Vec<String>,
    requires: Vec<Bound>,
    methods: BTreeMap<String, Signature>,
}

/// Where a body is declared: the type parameters (with their bounds) of the `impl` block around it, or its trait.
#[derive(Debug, Clone, Default)]
pub struct Home<'p, 'ast> {
    pub outer: Vec<TypeParam>,
    pub of_trait: Option<(&'p TraitDecl<'ast>, &'p TraitMethod<'ast>)>,
}

/// What a function's body sees: its type parameters, the traits they implement, and the type of its `self`.
pub(super) struct Context {
    pub(super) generics: Vec<String>,
    pub(super) bounds: Bounds,
    pub(super) owner: Option<ValueType>,
}

/// A declared struct, enum or variant payload: its type parameters and its fields (`0`, `1`, .. for positions).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Fields {
    pub generics: Vec<String>,
    pub fields: Vec<(String, ValueType)>,
}

impl Fields {
    /// The type `name` (or the enum of a variant) with its own parameters as arguments.
    fn whole(&self, name: &str) -> ValueType {
        let args = self.generics.iter().cloned().map(ValueType::Param);
        ValueType::User(name.to_string(), args.collect())
    }

    /// The type of field `name` in a value of type `ty`.
    pub(super) fn field(&self, ty: &ValueType, name: &str) -> Option<ValueType> {
        let args = match ty {
            ValueType::User(_, args) => args.clone(),
            other => vec![opaque(other.opaque().unwrap_or(Why::Unfixed)); self.generics.len()],
        };
        let bound: Bindings = self.generics.iter().cloned().zip(args).collect();
        self.slot(name).map(|t| t.substitute(&bound))
    }

    fn slot(&self, name: &str) -> Option<&ValueType> {
        self.fields.iter().find(|(n, _)| n == name).map(|(_, t)| t)
    }

    /// The signature that makes a value of `whole` from the fields called `given`, in that order.
    pub(super) fn literal<'n>(
        &self,
        whole: &str,
        given: impl Iterator<Item = &'n str>,
    ) -> Signature {
        let slot = |n| self.slot(n).cloned().unwrap_or(opaque(Why::Undeclared));
        Signature {
            generics: self.generics.clone(),
            receiver: None,
            receiver_params: Vec::new(),
            params: given.map(slot).collect(),
            spelled: None,
            result: self.whole(whole),
        }
    }

    /// What a variant's name is worth without a call: the value, or the function that makes it.
    pub(super) fn variant(&self, enum_name: &str, want: Option<&ValueType>) -> ValueType {
        let whole = self.whole(enum_name);
        let mut bound = open(&self.generics);
        if let Some(w) = want {
            whole.bind(w, &mut bound);
        }
        if self.fields.is_empty() {
            return whole.substitute(&bound);
        }
        let params = self.fields.iter().map(|(_, t)| t.substitute(&bound));
        ValueType::Function {
            params: params.collect(),
            result: Box::new(whole.substitute(&bound)),
        }
    }
}

#[derive(Debug, Default)]
pub struct Declarations {
    /// Declared types, with their number of type parameters.
    types: BTreeMap<String, usize>,
    aliases: Table<(Vec<String>, Type)>,
    associated: Table<Type>,
    structs: Table<Fields>,
    /// The payload of each `Enum::Variant`.
    variants: Table<Fields>,
    values: Table<ValueType>,
    functions: Table<Signature>,
    /// Every signature a name is declared with (`X::from` for `From<int>` and for `From<string>`).
    each: BTreeMap<String, Vec<Signature>>,
    traits: Table<Trait>,
    /// What each imported name stands for (`use std::fs` binds `fs`).
    imports: BTreeMap<String, Vec<String>>,
    modules: Vec<String>,
}

/// Declarations by name. One name can be declared twice (in two modules, or by two traits a type implements), and which
/// of them a use means is not known here: only what both say is.
#[derive(Debug)]
struct Table<T> {
    known: BTreeMap<String, T>,
    differing: BTreeSet<String>,
}

impl<T> Default for Table<T> {
    fn default() -> Self {
        Table {
            known: BTreeMap::new(),
            differing: BTreeSet::new(),
        }
    }
}

impl<T: PartialEq> Table<T> {
    /// Take out `names` and what is declared under them (`Name::item`).
    fn forget(&mut self, names: &BTreeSet<String>) {
        self.known
            .retain(|n, _| !names.contains(n.split("::").next().unwrap_or(n)));
    }

    fn get(&self, name: &str) -> Option<&T> {
        self.known.get(name)
    }

    fn declare(&mut self, name: String, it: T) {
        self.declare_or(name, it, |_, _| None);
    }

    /// `common`: what two different declarations both say, if anything.
    fn declare_or(&mut self, name: String, it: T, common: impl Fn(&T, &T) -> Option<T>) {
        if self.differing.contains(&name) {
            return;
        }
        let it = match self.known.remove(&name) {
            Some(had) if had != it => common(&had, &it),
            _ => Some(it),
        };
        match it {
            Some(it) => drop(self.known.insert(name, it)),
            None => drop(self.differing.insert(name)),
        }
    }
}

/// What `use a::*` binds.
const EVERYTHING: &str = "*";

/// The names an import binds, each with the path it stands for: one, or those of a group (`use a::{b, c as d}`).
fn imported(path: &[String], alias: Option<&str>) -> Vec<(String, Vec<String>)> {
    let whole = path.join("::");
    let (module, group) = match whole.split_once("::{") {
        Some((module, group)) => (module, group.trim_end_matches('}')),
        None => {
            let bound = alias.or(path.last().map(String::as_str));
            return vec![(bound.unwrap_or_default().to_string(), path.to_vec())];
        }
    };
    let one = |item: &str| {
        let (name, bound) = item.split_once(" as ").unwrap_or((item, item));
        let path = format!("{module}::{}", name.trim());
        let bound = bound.trim().rsplit("::").next().unwrap_or_default();
        let path = path.split("::").map(str::to_string).collect();
        (bound.to_string(), path)
    };
    let items = group.split(',').map(str::trim);
    items.filter(|i| !i.is_empty()).map(one).collect()
}

/// Every name `items` declare, with how many inline modules it stands in.
fn declared_names(items: &[Item<'_>], f: &mut dyn FnMut(&str, usize)) {
    for item in items {
        match item {
            Item::Function { decl, .. } => f(&decl.name, 0),
            Item::Struct { decl, .. } => f(&decl.name, 0),
            Item::Enum { decl, .. } => f(&decl.name, 0),
            Item::Trait { decl, .. } => f(&decl.name, 0),
            Item::Const { name, .. } | Item::Static { name, .. } => f(name, 0),
            Item::TypeAlias { name, .. } => f(name, 0),
            Item::Mod { items, .. } => declared_names(items, &mut |n, depth| f(n, depth + 1)),
            _ => {}
        }
    }
}

fn names(params: &[TypeParam]) -> Vec<String> {
    params.iter().map(|p| p.name.clone()).collect()
}

/// `impl Boxed<T>` names the type `Boxed`.
fn bare(name: &str) -> &str {
    name.split('<').next().unwrap_or(name).trim()
}

fn leaf(name: &str) -> &str {
    name.rsplit([':', '.']).next().unwrap_or(name)
}

impl Declarations {
    pub fn of(program: &Program<'_>) -> Declarations {
        let mut d = Declarations::default();
        d.collect_names(&program.items);
        let elsewhere = d.elsewhere(&program.items);
        d.types.retain(|n, _| !elsewhere.contains(n));
        d.aliases.forget(&elsewhere);
        d.collect_types(&program.items);
        d.collect_functions(&program.items);
        d.structs.forget(&elsewhere);
        d.variants.forget(&elsewhere);
        d.values.forget(&elsewhere);
        d.functions.forget(&elsewhere);
        d.each
            .retain(|n, _| !elsewhere.contains(n.split("::").next().unwrap_or(n)));
        d.traits.forget(&elsewhere);
        d
    }

    /// Names this file declares that a use of them may not mean, because the file also imports the name from a module
    /// that is not its own, or imports everything another module has while it declares the name only in an inner one.
    fn elsewhere(&self, items: &[Item<'_>]) -> BTreeSet<String> {
        let own = |path: &[String]| {
            let module = path.len().checked_sub(2).map(|i| path[i].as_str());
            module.is_some_and(|m| self.modules.iter().any(|x| x == m))
        };
        let foreign = self.imports.iter().filter(|(_, path)| !own(path));
        let mut names: BTreeSet<String> = (foreign.clone()).map(|(n, _)| n.clone()).collect();
        if foreign.clone().any(|(n, _)| n == EVERYTHING) {
            let mut inner = BTreeSet::new();
            let mut outer = BTreeSet::new();
            declared_names(items, &mut |name, depth| {
                let level = if depth == 0 { &mut outer } else { &mut inner };
                level.insert(name.to_string());
            });
            names.extend(inner.difference(&outer).cloned());
        }
        names
    }

    fn collect_names(&mut self, items: &[Item<'_>]) {
        for item in items {
            match item {
                Item::Struct { decl, .. } => {
                    self.types.insert(decl.name.clone(), decl.type_params.len());
                }
                Item::Enum { decl, .. } => {
                    self.types.insert(decl.name.clone(), decl.type_params.len());
                }
                Item::TypeAlias {
                    name,
                    type_params,
                    target,
                    ..
                } => self
                    .aliases
                    .declare(name.clone(), (names(type_params), target.clone())),
                Item::Impl { block, .. } => {
                    for a in &block.associated_types {
                        if let Some(t) = &a.concrete_type {
                            self.associated.declare(
                                format!("{}::{}", bare(&block.type_name), a.name),
                                t.clone(),
                            );
                        }
                    }
                }
                Item::Use { path, alias, .. } => {
                    for (bound, path) in imported(path, alias.as_deref()) {
                        self.imports.insert(bound, path);
                    }
                }
                Item::Mod { name, items, .. } => {
                    self.modules.push(name.clone());
                    self.collect_names(items);
                }
                _ => {}
            }
        }
    }

    /// The value type `t` spells inside a declaration with type parameters `generics`, in `impl owner`.
    pub fn read(&self, t: &Type, generics: &[String], owner: Option<&ValueType>) -> ValueType {
        let resolve: &Resolve = &|name, args| self.resolve(name, args, generics, owner);
        ValueType::declared(t, resolve)
    }

    fn resolve(
        &self,
        name: &str,
        args: Vec<ValueType>,
        generics: &[String],
        owner: Option<&ValueType>,
    ) -> Option<ValueType> {
        if generics.iter().any(|g| g == name) {
            return Some(ValueType::Param(name.to_string()));
        }
        if name == "Self" {
            return owner.cloned();
        }
        if let Some(assoc) = name.strip_prefix("Self::") {
            let owner_name = match owner {
                Some(ValueType::User(n, _)) => n,
                // In a trait: the implementing type says.
                Some(ValueType::Param(_)) => return Some(opaque(Why::Trait)),
                _ => return None,
            };
            let t = self.associated.get(&format!("{owner_name}::{assoc}"))?;
            return Some(self.read(t, generics, owner));
        }
        let name = leaf(name);
        if let Some((params, target)) = self.aliases.get(name) {
            let bound = params.iter().cloned().zip(args).collect();
            return Some(self.read(target, params, None).substitute(&bound));
        }
        if let Some(n) = self.types.get(name) {
            let mut args = args;
            args.resize(*n, ValueType::Opaque(Why::Unfixed));
            return Some(ValueType::User(name.to_string(), args));
        }
        // A type a std module declares: only its module knows it (a core type keeps its own surface).
        let from_std = self
            .imports
            .get(name)
            .is_some_and(|p| p.first().is_some_and(|m| m == "std"));
        let core = !matches!(
            ValueType::declared(
                &Type::Parameterized(name.to_string(), Vec::new()),
                &|_, _| None
            ),
            ValueType::Opaque(Why::Undeclared)
        );
        (from_std && !core).then_some(ValueType::Opaque(Why::StdModule))
    }

    fn collect_types(&mut self, items: &[Item<'_>]) {
        for item in items {
            match item {
                Item::Struct { decl, .. } => {
                    let generics = names(&decl.type_params);
                    let positions = decl
                        .tuple_fields
                        .iter()
                        .flatten()
                        .enumerate()
                        .map(|(i, t)| (i.to_string(), t));
                    let named = decl.fields.iter().map(|f| (f.name.clone(), &f.field_type));
                    let fields = named
                        .chain(positions)
                        .map(|(n, t)| (n, self.read(t, &generics, None)))
                        .collect();
                    self.structs
                        .declare(decl.name.clone(), Fields { generics, fields });
                }
                Item::Enum { decl, .. } => {
                    let generics = names(&decl.type_params);
                    for v in &decl.variants {
                        let fields = match &v.data {
                            EnumVariantData::Unit => Vec::new(),
                            EnumVariantData::Tuple(ts) => ts
                                .iter()
                                .enumerate()
                                .map(|(i, t)| (i.to_string(), self.read(t, &generics, None)))
                                .collect(),
                            EnumVariantData::Struct(fs) => fs
                                .iter()
                                .map(|(n, t)| (n.clone(), self.read(t, &generics, None)))
                                .collect(),
                        };
                        self.variants.declare(
                            format!("{}::{}", decl.name, v.name),
                            Fields {
                                generics: generics.clone(),
                                fields,
                            },
                        );
                    }
                }
                Item::Const { name, type_, .. }
                | Item::Static { name, type_, .. }
                | Item::ExternLet { name, type_, .. } => {
                    let t = self.read(type_, &[], None);
                    self.values.declare(name.clone(), t);
                }
                Item::Mod { items, .. } => self.collect_types(items),
                _ => {}
            }
        }
    }

    fn collect_functions(&mut self, items: &[Item<'_>]) {
        for item in items {
            match item {
                Item::Function { decl, .. } => self.add(
                    None,
                    &[],
                    &decl.name,
                    &names(&decl.type_params),
                    &decl.parameters,
                    &decl.return_type,
                ),
                Item::Impl { block, .. } => {
                    let generics = names(&block.type_params);
                    let owner = self.owner(&block.type_name, &generics);
                    for f in &block.functions {
                        self.add(
                            Some(&owner),
                            &generics,
                            &format!("{}::{}", bare(&block.type_name), f.name),
                            &names(&f.type_params),
                            &f.parameters,
                            &f.return_type,
                        );
                    }
                    // A default method of the trait is a method of every type that implements it.
                    let defaults: Vec<&TraitMethod> = match &block.trait_name {
                        Some(t) => items
                            .iter()
                            .filter_map(|i| match i {
                                Item::Trait { decl, .. } if decl.name == leaf(t) => {
                                    Some(&decl.methods)
                                }
                                _ => None,
                            })
                            .flatten()
                            .filter(|m| {
                                m.body.is_some()
                                    && !block.functions.iter().any(|f| f.name == m.name)
                            })
                            .collect(),
                        None => Vec::new(),
                    };
                    for m in defaults {
                        self.add(
                            Some(&owner),
                            &generics,
                            &format!("{}::{}", bare(&block.type_name), m.name),
                            &names(&m.type_params),
                            &m.parameters,
                            &m.return_type,
                        );
                    }
                }
                Item::Trait { decl, .. } => {
                    let t = self.read_trait(decl);
                    self.traits.declare(decl.name.clone(), t);
                }
                Item::Mod { items, .. } => self.collect_functions(items),
                _ => {}
            }
        }
    }

    /// The type an `impl` block is for.
    pub fn owner(&self, type_name: &str, generics: &[String]) -> ValueType {
        let name = bare(type_name);
        match self.types.get(name) {
            Some(n) => {
                let mut args: Vec<ValueType> = generics
                    .iter()
                    .take(*n)
                    .map(|g| ValueType::Param(g.clone()))
                    .collect();
                args.resize(*n, ValueType::Opaque(Why::Unfixed));
                ValueType::User(name.to_string(), args)
            }
            None => self.read(&Type::Custom(name.to_string()), generics, None),
        }
    }

    fn add(
        &mut self,
        owner: Option<&ValueType>,
        outer: &[String],
        name: &str,
        own: &[String],
        params: &[Parameter<'_>],
        result: &Option<Type>,
    ) {
        let generics: Vec<String> = outer.iter().chain(own).cloned().collect();
        let sig = self.signature(owner, generics, params, result);
        let each = self.each.entry(name.to_string()).or_default();
        if !each.contains(&sig) {
            each.push(sig.clone());
        }
        self.functions
            .declare_or(name.to_string(), sig, Signature::common);
    }

    fn signature(
        &self,
        owner: Option<&ValueType>,
        generics: Vec<String>,
        params: &[Parameter<'_>],
        result: &Option<Type>,
    ) -> Signature {
        Signature {
            receiver_params: Vec::new(),
            spelled: None,
            receiver: owner
                .filter(|_| params.iter().any(|p| p.name == "self"))
                .cloned(),
            params: params
                .iter()
                .filter(|p| p.name != "self")
                .map(|p| self.read(&p.type_, &generics, owner))
                .collect(),
            result: result
                .as_ref()
                .map_or(ValueType::Unit, |t| self.read(t, &generics, owner)),
            generics,
        }
    }

    fn read_trait(&self, t: &TraitDecl<'_>) -> Trait {
        let owner = ValueType::Param(IMPLEMENTING.to_string());
        let outer: Vec<String> = [IMPLEMENTING.to_string()]
            .into_iter()
            .chain(t.generics.iter().cloned())
            .collect();
        let method = |m: &TraitMethod<'_>| {
            let generics = outer.iter().cloned().chain(names(&m.type_params)).collect();
            let sig = self.signature(Some(&owner), generics, &m.parameters, &m.return_type);
            (m.name.clone(), sig)
        };
        Trait {
            requires: self.read_bounds(&t.supertraits, &outer, Some(&owner)),
            methods: t.methods.iter().map(method).collect(),
            generics: t.generics.clone(),
        }
    }

    /// The traits `bounds` name, as the parser keeps them: text.
    fn read_bounds(
        &self,
        bounds: &[String],
        generics: &[String],
        owner: Option<&ValueType>,
    ) -> Vec<Bound> {
        let read = |text: &String| {
            let tokens = crate::lexer::Lexer::new(text).tokenize_with_locations();
            match crate::parser_impl::Parser::new(tokens).parse_type().ok()? {
                Type::Custom(n) => Some((leaf(&n).to_string(), Vec::new())),
                Type::Parameterized(n, args) => {
                    let args = args.iter().map(|t| self.read(t, generics, owner));
                    Some((leaf(&n).to_string(), args.collect()))
                }
                _ => None,
            }
        };
        bounds.iter().filter_map(read).collect()
    }

    /// What the traits `bounds` declare as `method` (the traits they require included), and what the type parameters of
    /// the declaring trait stand for. `None` when no trait of the program has it, or two have.
    pub(super) fn trait_method(
        &self,
        bounds: &[Bound],
        method: &str,
    ) -> Option<(Signature, Bindings)> {
        let mut left: Vec<Bound> = bounds.to_vec();
        let mut seen: Vec<Bound> = Vec::new();
        let mut found = None;
        while let Some(bound) = left.pop() {
            if seen.contains(&bound) {
                continue;
            }
            let Some(t) = self.traits.get(&bound.0) else {
                seen.push(bound);
                continue;
            };
            let known: Bindings = t.generics.iter().cloned().zip(bound.1.clone()).collect();
            if let Some(sig) = t.methods.get(method) {
                if found.is_some() {
                    return None;
                }
                found = Some((sig.clone(), known.clone()));
            }
            left.extend(t.requires.iter().map(|(n, args)| {
                let args = args.iter().map(|a| a.substitute(&known));
                (n.clone(), args.collect())
            }));
            seen.push(bound);
        }
        found
    }

    /// The declared type of a constant.
    pub(super) fn constant(&self, name: &str) -> Option<&ValueType> {
        self.values.get(name)
    }

    /// The declared type an alias path starts with (`Kind::Line` for `type Kind = Shape` is `Shape::Line`).
    pub fn unaliased(&self, path: &str) -> String {
        let (head, rest) = path
            .split_once("::")
            .map_or((path, ""), |(h, _)| (h, &path[h.len()..]));
        match self.aliases.get(head).map(|(_, t)| self.read(t, &[], None)) {
            Some(ValueType::User(n, _)) => format!("{n}{rest}"),
            _ => path.to_string(),
        }
    }

    /// The fields of a struct by its name, or of a variant by `Enum::Variant`.
    pub fn fields(&self, name: &str) -> Option<&Fields> {
        self.structs
            .get(leaf(name))
            .filter(|_| !self.is_variant(name))
            .or_else(|| self.variant(name).map(|(_, f)| f))
    }

    fn is_variant(&self, name: &str) -> bool {
        self.variant(name).is_some()
    }

    /// The enum and payload a variant path names (`Shape::Circle`, `geometry::Shape::Circle`, or a bare `Circle`
    /// when one enum has it).
    pub fn variant(&self, path: &str) -> Option<(&str, &Fields)> {
        let path = path.replace('.', "::");
        let parts: Vec<&str> = path.split("::").collect();
        if let [.., e, v] = parts.as_slice() {
            let (key, fields) = self.variants.known.get_key_value(&format!("{e}::{v}"))?;
            return Some((key.split("::").next()?, fields));
        }
        let suffix = format!("::{path}");
        let mut all = self
            .variants
            .known
            .iter()
            .filter(|(k, _)| k.ends_with(&suffix));
        match (all.next(), all.next()) {
            (Some((k, f)), None) => Some((k.split("::").next()?, f)),
            _ => None,
        }
    }

    /// A free function by name, or a method by `Type::method`, however far the path is qualified. A name declared more
    /// than once has what its declarations agree on.
    pub fn function(&self, path: &str) -> Option<&Signature> {
        self.functions.get(self.declared_path(path)?)
    }

    /// Every signature `path` is declared with.
    pub fn signatures(&self, path: &str) -> &[Signature] {
        let each = self.declared_path(path).and_then(|p| self.each.get(p));
        each.map_or(&[], Vec::as_slice)
    }

    /// The name `path` is declared under: `Type::method`, or `f` for `module::f` of one of the program's own modules.
    fn declared_path(&self, path: &str) -> Option<&str> {
        let parts: Vec<&str> = path.split("::").collect();
        let short = parts.len().saturating_sub(2);
        let find = |name: &str| self.each.get_key_value(name).map(|(n, _)| n.as_str());
        find(&parts[short..].join("::")).or_else(|| {
            let owner = parts.len().checked_sub(2).map(|i| parts[i]);
            let own_module = owner.is_none_or(|m| {
                self.modules.iter().any(|x| x == m) || matches!(m, "crate" | "self" | "super")
            });
            own_module.then(|| find(leaf(path))).flatten()
        })
    }

    /// The signature that makes the variant or tuple struct `path` names.
    pub(super) fn constructor(&self, path: &str) -> Option<Signature> {
        let (made, f) = match self.variant(path) {
            Some((e, f)) => (e, f),
            None => (path.rsplit("::").next()?, self.fields(path)?),
        };
        Some(f.literal(made, f.fields.iter().map(|(n, _)| n.as_str())))
    }

    /// The signature of `path` for the values `given` (a method's receiver first): of several declarations of the name, the
    /// only one that takes them, and what all of them agree on when that is not one.
    pub(super) fn function_taking(&self, path: &str, given: &[Found]) -> Option<&Signature> {
        let takes = |s: &&Signature| {
            let slots = s.receiver.iter().chain(&s.params);
            slots.clone().count() == given.len() && slots.zip(given).all(|(t, f)| !f.clashes(t))
        };
        let mut fit = self.signatures(path).iter().filter(takes);
        match (fit.next(), fit.next()) {
            (Some(one), None) => Some(one),
            _ => self.function(path),
        }
    }

    /// The result of the operator `method` on `operands`, the first of a user type that implements it.
    pub(super) fn operator(&self, operands: &[Found], method: &str) -> ValueType {
        let Some((ty @ ValueType::User(name, _), rest)) =
            operands.split_first().map(|(f, rest)| (&f.ty, rest))
        else {
            return opaque(Why::NoRule);
        };
        let Some(sig) = self.function_taking(&format!("{name}::{method}"), operands) else {
            return opaque(Why::Trait);
        };
        let mut bound = open(&sig.generics);
        if let Some(r) = &sig.receiver {
            r.bind(ty, &mut bound);
        }
        for (slot, f) in sig.params.iter().zip(rest) {
            slot.bind(&f.ty, &mut bound);
        }
        sig.result.substitute(&bound)
    }

    pub fn is_type(&self, name: &str) -> bool {
        self.types.contains_key(leaf(name)) || self.aliases.get(leaf(name)).is_some()
    }

    /// The std module path a name was imported from (`strings` after `use std::strings`), or `std::..` itself.
    pub fn is_std(&self, name: &str) -> bool {
        let first = name.split("::").next().unwrap_or(name);
        first == "std"
            || self
                .imports
                .get(first)
                .is_some_and(|p| p.first().is_some_and(|m| m == "std"))
    }

    pub fn is_module(&self, name: &str) -> bool {
        self.modules.iter().any(|m| m == name) || self.imports.contains_key(name)
    }

    /// What the body of `f` sees, declared at `home`.
    pub(super) fn context(&self, f: &FunctionDecl<'_>, home: &Home<'_, '_>) -> Context {
        let own = match home.of_trait {
            Some((_, m)) => m.type_params.clone(),
            None => bounded(&f.type_params, &f.where_clause),
        };
        let mut generics: Vec<String> = home
            .outer
            .iter()
            .chain(&own)
            .map(|p| p.name.clone())
            .collect();
        let mut bounds = Bounds::new();
        let owner = match home.of_trait {
            // `self` in a trait's default method is whatever type implements the trait.
            Some((t, _)) => {
                generics.extend(t.generics.iter().cloned());
                let args = t.generics.iter().cloned().map(ValueType::Param).collect();
                bounds.insert(IMPLEMENTING.to_string(), vec![(t.name.clone(), args)]);
                Some(ValueType::Param(IMPLEMENTING.to_string()))
            }
            None => f
                .parent_type
                .as_ref()
                .map(|p| self.owner(p, &names(&home.outer))),
        };
        for p in home.outer.iter().chain(&own) {
            let of = self.read_bounds(&p.bounds, &generics, owner.as_ref());
            bounds.entry(p.name.clone()).or_default().extend(of);
        }
        Context {
            generics,
            bounds,
            owner,
        }
    }
}

/// `params` with the bounds a `where` clause adds.
pub fn bounded(params: &[TypeParam], clause: &[(String, Vec<String>)]) -> Vec<TypeParam> {
    let mut all = params.to_vec();
    for p in &mut all {
        let more = clause.iter().filter(|(n, _)| *n == p.name);
        p.bounds.extend(more.flat_map(|(_, b)| b.iter().cloned()));
    }
    all
}
