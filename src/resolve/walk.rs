//! Phase 3: walk every body, track local bindings, and resolve each call expression.

use super::collect::{Body, BodyCode};
use super::def::{DefId, DefKind};
use super::glob_clash::NameUse;
use super::lookup::{Found, Ns};
use super::lookup_walk::Lookups;
use super::paths::Ctx;
use super::res::{AmbiguousMethod, ExtensionCall, ExtensionCallKind, OpenTraitCall};
use super::res::{CallKind, CallResolution, ExprKey, FnRef, Reason, Res};
use crate::parser::ast::core::{EnumPatternBinding, Expression, MatchArm, Pattern, Statement};
use crate::parser::ast::operators::UnaryOp;
use crate::parser::ast::types::SourceLocation;
use crate::parser::Type;
use std::collections::{HashMap, HashSet};

use super::res::ReceiverTy;

/// What walking the bodies finds.
pub struct Walked {
    pub calls: Vec<CallResolution>,
    pub fn_refs: Vec<FnRef>,
    pub ambiguous_methods: Vec<AmbiguousMethod>,
    pub open_trait_calls: Vec<OpenTraitCall>,
    pub extension_calls: Vec<ExtensionCall>,
    /// Every name a body looks up in its module's scope (not a local), where it is written: what two globs may both offer
    /// (`glob_clash`, WJ0215).
    pub names: Vec<NameUse>,
}

/// Resolve every call in every collected body.
pub fn resolve_bodies(c: &Lookups<'_, '_>) -> Walked {
    let mut out = Vec::new();
    let mut refs = Vec::new();
    let mut ambiguous = Vec::new();
    let mut open = Vec::new();
    let mut extensions = Vec::new();
    let mut names = Vec::new();
    for body in &c.bodies {
        let generics: Vec<String> = body.generics.clone();
        let ctx = Ctx {
            module: body.module,
            impl_idx: body.impl_idx,
            trait_def: body.trait_def,
            generics: &generics,
        };
        let mut w = Walker {
            c,
            ctx,
            body,
            locals: vec![HashSet::new()],
            types: vec![HashMap::new()],
            out: &mut out,
            refs: &mut refs,
            ambiguous: &mut ambiguous,
            open: &mut open,
            extensions: &mut extensions,
            names: &mut names,
        };
        w.run();
    }
    Walked {
        calls: out,
        fn_refs: refs,
        ambiguous_methods: ambiguous,
        open_trait_calls: open,
        extension_calls: extensions,
        names,
    }
}

/// A value's type, as far as finding the impls that answer a method call on it needs.
#[derive(Debug, Clone, PartialEq)]
enum Ty {
    /// A struct or enum of the program.
    Def(DefId),
    /// `Vec<T>`, `[T; N]`, `[T]`: its elements are `T`.
    Seq(Box<Ty>),
    /// `Option<T>` / `Result<T, E>`: `?`, `unwrap()` and `expect()` give `T`.
    Wrap(Box<Ty>),
    /// A type declared outside the program that its `use` names, by its declared name.
    Import(String),
    /// What a function declared outside the program returns, by the function's path.
    ResultOf(String),
    /// Not a value: the function, type or module that a `use` in the body brings into scope.
    Item,
}

struct Walker<'w, 'c, 'a> {
    c: &'c Lookups<'c, 'a>,
    ctx: Ctx<'w>,
    body: &'w Body<'a>,
    locals: Vec<HashSet<String>>,
    /// The type of each local whose type the declarations fix (`None`: bound, type unknown), per scope like `locals`.
    types: Vec<HashMap<String, Option<Ty>>>,
    out: &'w mut Vec<CallResolution>,
    refs: &'w mut Vec<FnRef>,
    ambiguous: &'w mut Vec<AmbiguousMethod>,
    open: &'w mut Vec<OpenTraitCall>,
    extensions: &'w mut Vec<ExtensionCall>,
    names: &'w mut Vec<NameUse>,
}

impl<'w, 'c, 'a> Walker<'w, 'c, 'a> {
    fn run(&mut self) {
        let self_def = self.body_self_def();
        // a signature's types are uses, located at the function (its line holds them)
        let at = self
            .body
            .owner
            .and_then(|d| self.c.defs.get(d).location.clone());
        for p in self.body.params {
            self.type_use(&p.type_, &at);
        }
        if let Some(ret) = self
            .body
            .owner
            .and_then(|d| self.c.decls.get(&d))
            .and_then(|f| f.return_type.as_ref())
        {
            self.type_use(ret, &at);
        }
        for p in self.body.params {
            self.bind(&p.name);
            if let Some(pat) = &p.pattern {
                self.bind_pattern(pat);
            }
            if p.pattern.is_none() {
                // `self` in an impl's method is the impl's type; in a trait's default method it is the generic `Self`
                let ty = if p.name == "self" { self_def.map(Ty::Def) } else { self.written_ty(self.ctx.module, &p.type_, self_def) };
                self.set_type(&p.name, ty);
            }
        }
        match &self.body.code {
            BodyCode::Stmts(stmts) => self.block(stmts),
            BodyCode::Expr(e) => self.expr(e),
        }
    }

    fn bind(&mut self, name: &str) {
        if let Some(top) = self.locals.last_mut() {
            top.insert(name.to_string());
        }
        if let Some(top) = self.types.last_mut() {
            top.insert(name.to_string(), None);
        }
    }

    fn set_type(&mut self, name: &str, ty: Option<Ty>) {
        if let Some(top) = self.types.last_mut() {
            top.insert(name.to_string(), ty);
        }
    }

    /// The type `Self` names in this body: the impl's type (none in a trait's default method or a free function).
    fn body_self_def(&self) -> Option<DefId> {
        self.body.impl_idx.and_then(|i| self.c.impls[i].self_def)
    }

    /// What a written type is, as far as method lookup cares, by `module`'s scope (`Self` is `self_def`): a struct or
    /// enum of the program, a sequence of one (`Vec<T>`, `[T; N]`, `[T]`), or an `Option`/`Result` around one.
    fn written_ty(&self, module: DefId, t: &Type, self_def: Option<DefId>) -> Option<Ty> {
        match t {
            Type::Reference(t) | Type::MutableReference(t) => self.written_ty(module, t, self_def),
            Type::Vec(e) | Type::Array(e, _) => Some(Ty::Seq(Box::new(self.written_ty(module, e, self_def)?))),
            Type::Option(e) | Type::Result(e, _) => Some(Ty::Wrap(Box::new(self.written_ty(module, e, self_def)?))),
            Type::Parameterized(n, args) => match (n.as_str(), args.first()) {
                ("Vec", Some(e)) => Some(Ty::Seq(Box::new(self.written_ty(module, e, self_def)?))),
                ("Option" | "Result", Some(e)) => {
                    Some(Ty::Wrap(Box::new(self.written_ty(module, e, self_def)?)))
                }
                _ => self.named_ty(module, n, self_def),
            },
            Type::Custom(n) => self.named_ty(module, n, self_def),
            _ => None,
        }
    }

    /// The struct or enum a written type name denotes in `module` (`Self` is `self_def`).
    fn named_def(&self, module: DefId, name: &str, self_def: Option<DefId>) -> Option<DefId> {
        if name == "Self" {
            return self_def;
        }
        let segs: Vec<String> = name.split("::").map(str::to_string).collect();
        match self.c.resolve_type_path(module, &segs).as_slice() {
            [Found::Def(d)] => {
                let d = *d;
                matches!(self.c.defs.get(d).kind, DefKind::Struct | DefKind::Enum).then_some(d)
            }
            _ => None,
        }
    }

    /// [`Self::named_def`], or the type outside the program that a `use` of `module` brings in under `name`.
    fn named_ty(&self, module: DefId, name: &str, self_def: Option<DefId>) -> Option<Ty> {
        if let Some(d) = self.named_def(module, name, self_def) {
            return Some(Ty::Def(d));
        }
        if name == "Self" || self.ctx.generics.iter().any(|g| g == name) {
            return None;
        }
        let segs: Vec<String> = name.split("::").map(str::to_string).collect();
        match self.c.resolve_type_path(module, &segs).as_slice() {
            // a lone name is no import: a type parameter of the function that declares it, or an undeclared type
            [Found::External(path)] if path.len() > 1 => path.last().cloned().map(Ty::Import),
            _ => None,
        }
    }

    fn local_type(&self, name: &str) -> Option<Ty> {
        self.types
            .iter()
            .rev()
            .find_map(|m| m.get(name))
            .cloned()
            .flatten()
    }

    /// The type of the value `e` evaluates to, where the program's declarations fix it: a local with a known type, a
    /// struct literal, the result of a function, associated function, enum variant or method whose declared return type
    /// names one, a field of a struct, an element of a sequence, and `?`, `unwrap()` or `expect()` on an `Option` or
    /// `Result`. `None` when the declarations do not say (generic parameters, closures, library values).
    fn ty_of(&self, e: &Expression<'_>) -> Option<Ty> {
        match e {
            Expression::Identifier { name, .. } if self.is_local(name) => self.local_type(name),
            Expression::StructLiteral { name, .. } => {
                self.named_ty(self.ctx.module, name, self.body_self_def())
            }
            Expression::Call {
                function: Expression::Identifier { name, .. },
                ..
            } => self.call_result_ty(name),
            Expression::MethodCall { object, method, .. } => {
                self.method_result_ty(self.ty_of(object)?, method)
            }
            Expression::FieldAccess { object, field, .. } => {
                let Ty::Def(d) = self.ty_of(object)? else {
                    return None;
                };
                let f = self
                    .c
                    .struct_decls
                    .get(&d)?
                    .fields
                    .iter()
                    .find(|f| f.name == *field)?;
                self.written_ty(self.c.defs.get(d).module, &f.field_type, Some(d))
            }
            Expression::Index { object, index, .. }
                if !matches!(index, Expression::Range { .. }) =>
            {
                match self.ty_of(object)? {
                    Ty::Seq(t) => Some(*t),
                    _ => None,
                }
            }
            Expression::TryOp { expr, .. } => match self.ty_of(expr)? {
                Ty::Wrap(t) => Some(*t),
                _ => None,
            },
            Expression::Unary { op: UnaryOp::Ref | UnaryOp::MutRef | UnaryOp::Deref, operand, .. } => self.ty_of(operand),
            Expression::Array { elements, .. } => Some(Ty::Seq(Box::new(self.ty_of(elements.first()?)?))),
            Expression::MacroInvocation { name, args, .. } if name == "vec" => Some(Ty::Seq(Box::new(self.ty_of(args.first()?)?))),
            _ => None,
        }
    }

    /// The declared result of calling `f(..)` / `a::f(..)` / `T::new(..)` / `E::V(..)` / a tuple struct `P(..)`.
    fn call_result_ty(&self, name: &str) -> Option<Ty> {
        let res = if name.contains("::") {
            let segs: Vec<&str> = name.split("::").collect();
            self.c.resolve_path(&self.ctx, &segs)
        } else if self.is_local(name) {
            return None;
        } else {
            self.c.resolve_free(&self.ctx, name)
        };
        let id = match res {
            Res::Def(id) => id,
            Res::Unresolved(Reason::External(path)) => return Some(Ty::ResultOf(path)),
            _ => return None,
        };
        let def = self.c.defs.get(id);
        match def.kind {
            DefKind::Fn | DefKind::ExternFn => self.returns(id, def.module, None),
            DefKind::AssocFn { owner } | DefKind::Method { owner } => {
                let imp = self.c.impls.iter().find(|i| i.def == owner)?;
                self.returns(id, imp.module, imp.self_def)
            }
            DefKind::Variant { owner } => Some(Ty::Def(owner)),
            DefKind::Struct => Some(Ty::Def(id)),
            _ => None,
        }
    }

    fn returns(&self, f: DefId, module: DefId, self_def: Option<DefId>) -> Option<Ty> {
        let decl = self.c.decls.get(&f)?;
        self.written_ty(module, decl.return_type.as_ref()?, self_def)
    }

    /// The declared result of `x.method(..)` for `x` of type `recv`: the method of the type's impls (inherent first; one
    /// trait's otherwise) or a trait's default, with `Self` the type; for an `Option`/`Result`, `unwrap()`/`expect()`.
    fn method_result_ty(&self, recv: Ty, method: &str) -> Option<Ty> {
        let d = match recv {
            Ty::Def(d) => d,
            Ty::Wrap(t) if matches!(method, "unwrap" | "expect") => return Some(*t),
            Ty::Seq(_) if matches!(method, "iter" | "iter_mut" | "into_iter" | "clone") => return Some(recv),
            _ => return None,
        };
        let mut found: Vec<Ty> = Vec::new();
        for &i in self.c.impls_of.get(&d).into_iter().flatten() {
            let imp = &self.c.impls[i];
            let fns = imp.fns.iter().copied().filter(|f| self.c.defs.get(*f).name == method);
            let tys: Vec<Option<Ty>> = fns.map(|f| self.returns(f, imp.module, Some(d))).collect();
            if imp.trait_def.is_none() && !tys.is_empty() {
                return tys.into_iter().next().flatten(); // an inherent method wins
            }
            found.extend(tys.into_iter().flatten());
            if let (Some(tr), true) = (imp.trait_def, imp.fns.iter().all(|f| self.c.defs.get(*f).name != method)) {
                let decl = self.c.trait_decls.get(&tr);
                if let Some(m) = decl.and_then(|t| t.methods.iter().find(|m| m.name == method && m.body.is_some())) {
                    found.extend(m.return_type.as_ref().and_then(|t| self.written_ty(self.c.defs.get(tr).module, t, Some(d))));
                }
            }
        }
        found.dedup();
        match found.as_slice() {
            [one] => Some(one.clone()),
            _ => None,
        }
    }

    /// Is trait `tr` in scope in the current module: declared there, imported under some name, or brought in by a glob
    /// (`use a::*` makes `a`'s traits callable on a value just as `use a::Port` does)?
    fn trait_in_scope(&self, tr: DefId) -> bool {
        let module = self.ctx.module;
        if self.c.defs.get(tr).module == module {
            return true;
        }
        let Some(scope) = self.c.modules.get(&module) else { return false };
        scope.uses.iter().any(|u| match &u.binding {
            super::uses::Binding::Named(n) => self.c.lookup(module, n, Ns::Type).contains(&Found::Def(tr)),
            super::uses::Binding::Glob => {
                let name = &self.c.defs.get(tr).name;
                self.c.lookup(module, name, Ns::Type).contains(&Found::Def(tr))
            }
        })
    }

    /// `x.m(..)` where the type of `x` (whatever expression it is, see [`Self::ty_of`]) has no inherent `m` and two
    /// traits in scope provide one (E0034).
    fn check_ambiguous(&mut self, call: &Expression<'_>, object: &Expression<'_>, method: &str) {
        let ty = match self.ty_of(object) {
            Some(Ty::Def(ty)) => ty,
            // the type is not one the program declares: the running program knows it
            None | Some(Ty::Import(_) | Ty::ResultOf(_)) => {
                return self.open_call(call, object, method)
            }
            Some(_) => return, // a sequence's or an option's methods are the library's
        };
        let mut providers: Vec<DefId> = Vec::new();
        // extension methods (an inherent impl another package adds to the type), by package: imported here or not
        let own_package = self.c.crate_root_of(self.c.defs.get(ty).module);
        let (mut imported, mut hidden): (Vec<DefId>, Vec<DefId>) = (Vec::new(), Vec::new());
        for &i in self.c.impls_of.get(&ty).into_iter().flatten() {
            let imp = &self.c.impls[i];
            let defines = imp.fns.iter().any(|f| self.c.defs.get(*f).name == method);
            match imp.trait_def {
                None if defines => {
                    let package = self.c.crate_root_of(imp.module);
                    if package == own_package {
                        return; // the type's own inherent method wins over every extension and trait
                    }
                    let list = if self.c.package_visible_in(self.ctx.module, package) {
                        &mut imported
                    } else {
                        &mut hidden
                    };
                    if !list.contains(&package) {
                        list.push(package);
                    }
                }
                None => {}
                Some(tr) => {
                    let default = self.c.members.get(&tr).into_iter().flatten().any(|m| {
                        let d = self.c.defs.get(*m);
                        d.name == method && matches!(d.kind, DefKind::TraitMethod { .. })
                    });
                    if (defines || default) && !providers.contains(&tr) {
                        providers.push(tr);
                    }
                }
            }
        }
        let visible: Vec<DefId> = providers.into_iter().filter(|t| self.trait_in_scope(*t)).collect();
        let ext_kind = match (imported.len(), hidden.is_empty(), visible.is_empty()) {
            (2.., _, _) => Some((ExtensionCallKind::Ambiguous, imported)),
            (1, _, _) => return, // the one imported package's method answers
            (0, false, true) => Some((ExtensionCallKind::NotImported, hidden)),
            _ => None,
        };
        if let Some((kind, packages)) = ext_kind {
            self.extensions.push(ExtensionCall {
                method: method.to_string(),
                ty: self.c.defs.get(ty).name.clone(),
                packages: packages.iter().map(|p| self.c.package_name(*p)).collect(),
                kind,
                key: ExprKey(call as *const Expression<'_> as usize),
            });
            return;
        }
        if visible.len() > 1 {
            self.ambiguous.push(AmbiguousMethod {
                method: method.to_string(),
                ty: self.c.defs.get(ty).name.clone(),
                traits: visible.iter().map(|t| self.c.defs.get(*t).path.clone()).collect(),
                key: ExprKey(call as *const Expression<'_> as usize),
            });
        }
    }

    /// `x.m(..)` whose receiver's type the declarations do not fix: when two or more traits in scope declare `m`, record
    /// it for the interpreter, which knows the receiver's type when the call runs ([`OpenTraitCall`]). `self` in a trait's
    /// default method is not one: there `Self`'s bounds decide, not the traits in scope.
    fn open_call(&mut self, call: &Expression<'_>, object: &Expression<'_>, method: &str) {
        if self.body.impl_idx.is_none() && self.body.trait_def.is_some() && matches!(object, Expression::Identifier { name, .. } if name == "self") {
            return;
        }
        let mut traits: Vec<DefId> = Vec::new();
        for &m in self.c.methods_by_name.get(method).into_iter().flatten() {
            let d = self.c.defs.get(m);
            if let (DefKind::TraitMethod { owner }, true) = (d.kind, d.has_self) {
                if !traits.contains(&owner) && self.trait_in_scope(owner) {
                    traits.push(owner);
                }
            }
        }
        if traits.len() > 1 {
            self.open.push(OpenTraitCall { method: method.to_string(), traits, key: ExprKey(call as *const Expression<'_> as usize) });
        }
    }

    fn is_local(&self, name: &str) -> bool {
        self.locals.iter().any(|s| s.contains(name))
    }

    fn scoped<F: FnOnce(&mut Self)>(&mut self, f: F) {
        self.locals.push(HashSet::new());
        self.types.push(HashMap::new());
        f(self);
        self.types.pop();
        self.locals.pop();
    }

    fn block(&mut self, stmts: &[&Statement<'_>]) {
        self.scoped(|w| {
            for s in stmts {
                w.stmt(s);
            }
        });
    }

    fn stmt(&mut self, s: &Statement<'_>) {
        match s {
            Statement::Let {
                pattern,
                value,
                else_block,
                type_,
                location,
                ..
            } => {
                if let Some(t) = type_ {
                    self.type_use(t, location);
                }
                self.pattern_use(pattern, location);
                self.expr(value);
                if let Some(eb) = else_block {
                    self.block(eb);
                }
                // the type before the binding: `let t = t.inner` reads the outer `t`
                let ty = match (pattern, else_block, type_) {
                    (Pattern::Identifier(_) | Pattern::MutBinding(_), None, Some(t)) => self.written_ty(self.ctx.module, t, self.body_self_def()),
                    (Pattern::Identifier(_) | Pattern::MutBinding(_), None, None) => self.ty_of(value),
                    _ => None,
                };
                self.bind_pattern(pattern);
                if let Pattern::Identifier(n) | Pattern::MutBinding(n) = pattern {
                    self.set_type(n, ty);
                }
            }
            Statement::Const { name, value, .. } | Statement::Static { name, value, .. } => {
                self.expr(value);
                self.bind(name);
            }
            Statement::Assignment { target, value, .. } => {
                self.expr(target);
                self.expr(value);
            }
            Statement::Return { value, .. } => {
                if let Some(v) = value {
                    self.expr(v);
                }
            }
            Statement::Expression { expr, .. } => self.expr(expr),
            Statement::If {
                condition,
                then_block,
                else_block,
                ..
            } => {
                self.expr(condition);
                self.block(then_block);
                if let Some(eb) = else_block {
                    self.block(eb);
                }
            }
            Statement::Match {
                value,
                arms,
                location,
                ..
            } => {
                self.expr(value);
                let ty = self.ty_of(value);
                for arm in arms {
                    self.pattern_use(&arm.pattern, location);
                    self.arm(arm, ty.as_ref());
                }
            }
            Statement::For {
                pattern,
                iterable,
                body,
                location,
                ..
            } => {
                self.pattern_use(pattern, location);
                self.expr(iterable);
                let elem = match self.ty_of(iterable) {
                    Some(Ty::Seq(t)) => Some(*t),
                    _ => None,
                };
                self.scoped(|w| {
                    w.bind_pattern(pattern);
                    if let Pattern::Identifier(n) | Pattern::MutBinding(n) | Pattern::Ref(n) | Pattern::RefMut(n) = pattern {
                        w.set_type(n, elem);
                    }
                    w.block(body);
                });
            }
            Statement::While {
                condition, body, ..
            } => {
                self.expr(condition);
                self.block(body);
            }
            Statement::Loop { body, .. } => self.block(body),
            Statement::Defer { statement, .. } => self.stmt(statement),
            Statement::Use { path, alias, .. } => self.bind_body_use(path, alias.as_deref()),
            Statement::Break { .. } | Statement::Continue { .. } => {}
        }
    }

    /// `use a::b::f` / `use a::b::{f, g}` / `use a::f as h` inside a body: the names are in scope for the rest of the block.
    fn bind_body_use(&mut self, path: &[String], alias: Option<&str>) {
        let joined = path.join("::");
        if let Some((_, names)) = joined.split_once("::{") {
            for n in names.trim_end_matches('}').split(',').map(str::trim).filter(|n| !n.is_empty()) {
                let local = n.rsplit_once(" as ").map_or(n, |(_, a)| a);
                self.bind_item(local);
            }
        } else if let Some(last) = alias.or_else(|| joined.rsplit("::").next()) {
            if last != "*" {
                self.bind_item(last);
            }
        }
    }

    fn bind_item(&mut self, name: &str) {
        self.bind(name);
        self.set_type(name, Some(Ty::Item));
    }

    /// `name` is a parameter or a binding of the body, not an item that a `use` in the body names.
    fn is_value(&self, name: &str) -> bool {
        let ty = self.types.iter().rev().find_map(|scope| scope.get(name));
        self.is_local(name) && ty != Some(&Some(Ty::Item))
    }

    /// A match arm over a value of type `ty`: `x` binds the value, `Some(x)` / `Ok(x)` what an `Option`/`Result` holds.
    fn arm(&mut self, arm: &MatchArm<'_>, ty: Option<&Ty>) {
        self.scoped(|w| {
            w.bind_pattern(&arm.pattern);
            match (&arm.pattern, ty) {
                (Pattern::Identifier(n) | Pattern::MutBinding(n), Some(t)) => w.set_type(n, Some(t.clone())),
                (Pattern::EnumVariant(v, EnumPatternBinding::Single(n)), Some(Ty::Wrap(t))) if v == "Some" || v == "Ok" => {
                    w.set_type(n, Some((**t).clone()))
                }
                _ => {}
            }
            if let Some(g) = arm.guard {
                w.expr(g);
            }
            w.expr(arm.body);
        });
    }

    fn bind_pattern(&mut self, p: &Pattern<'_>) {
        match p {
            Pattern::Identifier(n)
            | Pattern::Ref(n)
            | Pattern::RefMut(n)
            | Pattern::MutBinding(n) => self.bind(n),
            Pattern::Tuple(ps) | Pattern::Or(ps) => ps.iter().for_each(|q| self.bind_pattern(q)),
            Pattern::Reference(q) => self.bind_pattern(q),
            Pattern::EnumVariant(_, b) => self.bind_enum_binding(b),
            Pattern::Wildcard | Pattern::Literal(_) | Pattern::Range { .. } => {}
        }
    }

    fn bind_enum_binding(&mut self, b: &EnumPatternBinding<'_>) {
        match b {
            EnumPatternBinding::Single(n) => self.bind(n),
            EnumPatternBinding::Tuple(ps) => ps.iter().for_each(|q| self.bind_pattern(q)),
            EnumPatternBinding::Struct(fields, _) => {
                fields.iter().for_each(|(_, q)| self.bind_pattern(q))
            }
            EnumPatternBinding::None | EnumPatternBinding::Wildcard => {}
        }
    }

    fn expr(&mut self, e: &Expression<'_>) {
        match e {
            Expression::Call {
                function,
                arguments,
                location,
            } => {
                self.call(e, function, arguments.len(), location);
                arguments.iter().for_each(|(_, a)| self.expr(a));
            }
            Expression::MethodCall {
                object,
                method,
                arguments,
                location,
                ..
            } => {
                if !self.module_dot_call(e, object, method, arguments.len()) {
                    self.expr(object);
                    self.check_ambiguous(e, object, method);
                    self.method_call(e, method, arguments.len(), location);
                    let ty = match self.ty_of(object) {
                        Some(Ty::Def(ty)) => Some(ReceiverTy::Def(ty)),
                        Some(Ty::Import(name)) => Some(ReceiverTy::Import(name)),
                        Some(Ty::ResultOf(path)) => Some(ReceiverTy::ResultOf(path)),
                        _ => None,
                    };
                    let names_module = matches!(object, Expression::Identifier { name, .. } if !self.is_value(name));
                    if let Some(call) = self
                        .out
                        .last_mut()
                        .filter(|_| ty.is_some() || !names_module)
                    {
                        call.receiver =
                            Some((ExprKey(*object as *const Expression<'_> as usize), ty));
                    }
                }
                arguments.iter().for_each(|(_, a)| self.expr(a));
            }
            Expression::Closure {
                parameters, body, ..
            } => self.scoped(|w| {
                // a typed parameter is written `name: type` (`f: fn(int) -> int`): the binding is the name
                parameters.iter().for_each(|p| w.bind(p.split(':').next().unwrap_or(p).trim().trim_start_matches("mut ")));
                w.expr(body);
            }),
            Expression::Block { statements, .. } => self.block(statements),
            Expression::Identifier { name, .. } => self.fn_ref(e, name),
            _ => self.expr_children(e),
        }
    }

    fn expr_children(&mut self, e: &Expression<'_>) {
        match e {
            Expression::Binary { left, right, .. } => {
                self.expr(left);
                self.expr(right);
            }
            Expression::Unary { operand, .. } => self.expr(operand),
            Expression::FieldAccess { object, .. } => self.expr(object),
            Expression::StructLiteral {
                name,
                fields,
                location,
            } => {
                self.type_name_use(name, location);
                fields.iter().for_each(|(_, v)| self.expr(v))
            }
            Expression::MapLiteral { pairs, .. } => pairs.iter().for_each(|(k, v)| {
                self.expr(k);
                self.expr(v);
            }),
            Expression::Range { start, end, .. } => {
                self.expr(start);
                self.expr(end);
            }
            Expression::Cast { expr, .. }
            | Expression::TryOp { expr, .. }
            | Expression::Await { expr, .. }
            | Expression::AsyncCall { expr, .. }
            | Expression::SpawnCall { expr, .. } => self.expr(expr),
            Expression::Index { object, index, .. } => {
                self.expr(object);
                self.expr(index);
            }
            Expression::Tuple { elements, .. } | Expression::Array { elements, .. } => {
                elements.iter().for_each(|x| self.expr(x))
            }
            Expression::MacroInvocation { args, .. } => args.iter().for_each(|x| self.expr(x)),
            Expression::Scope { body, .. } => self.expr(body),
            Expression::Select { arms, .. } => {
                for a in arms {
                    if let Some(s) = a.source {
                        self.expr(s);
                    }
                    self.scoped(|w| {
                        w.bind_pattern(&a.pattern);
                        w.expr(a.body);
                    });
                }
            }
            _ => {}
        }
    }

    /// A free function or `mod::f` used as a value.
    fn fn_ref(&mut self, e: &Expression<'_>, name: &str) {
        if self.is_local(name) {
            return;
        }
        self.name_use(name, &e.location());
        let res = if name.contains("::") {
            let segs: Vec<&str> = name.split("::").collect();
            self.c.resolve_path(&self.ctx, &segs)
        } else {
            self.c.resolve_free(&self.ctx, name)
        };
        if let Res::Def(id) = res {
            if matches!(self.c.defs.get(id).kind, DefKind::Fn | DefKind::ExternFn) {
                self.refs.push(FnRef { enclosing: self.body.owner, def: id, location: e.location() });
            }
        }
    }

    /// Record the scope lookup `written` (`f`, `a::f`) starts with: its first segment, in the value namespace when it is the
    /// whole name, else in the type namespace (a module or a type).
    fn name_use(&mut self, written: &str, location: &SourceLocation) {
        match written.split_once("::") {
            Some((head, _)) => self.record_use(head, Ns::Type, location),
            None => self.record_use(written, Ns::Value, location),
        }
    }

    /// Record the scope lookup a written type name (`Value`, `models::Value`) starts with: its first segment, in the type
    /// namespace. `Self` and the body's generic parameters are not looked up in the module.
    fn type_name_use(&mut self, written: &str, location: &SourceLocation) {
        let head = written.split("::").next().unwrap_or(written);
        if head != "Self" && !self.body.generics.iter().any(|g| g == head) {
            self.record_use(head, Ns::Type, location);
        }
    }

    /// Every type name written in `t` (`Value`, `Vec<Value>`, `fn(Value) -> int`), as [`Self::type_name_use`].
    fn type_use(&mut self, t: &Type, location: &SourceLocation) {
        match t {
            Type::Custom(n) => self.type_name_use(n, location),
            Type::Parameterized(n, args) => {
                self.type_name_use(n, location);
                args.iter().for_each(|a| self.type_use(a, location));
            }
            Type::Option(e)
            | Type::Vec(e)
            | Type::Array(e, _)
            | Type::Reference(e)
            | Type::MutableReference(e)
            | Type::RawPointer { pointee: e, .. } => self.type_use(e, location),
            Type::Result(a, b) => {
                self.type_use(a, location);
                self.type_use(b, location);
            }
            Type::Tuple(ts) => ts.iter().for_each(|x| self.type_use(x, location)),
            Type::FunctionPointer {
                params,
                return_type,
            }
            | Type::ClosureTrait {
                params,
                return_type,
                ..
            } => {
                params.iter().for_each(|x| self.type_use(x, location));
                if let Some(r) = return_type {
                    self.type_use(r, location);
                }
            }
            _ => {}
        }
    }

    /// The variants a pattern names (`Red(x)`, `Color::Red(x)`), as [`Self::name_use`]; `Some`, `Ok` and `Err` are the
    /// prelude's, which no glob offers. A bare `Red` is parsed as a binding (`Pattern::Identifier`) and is not recorded.
    fn pattern_use(&mut self, p: &Pattern<'_>, location: &SourceLocation) {
        match p {
            Pattern::EnumVariant(v, b) => {
                self.name_use(v, location);
                match b {
                    EnumPatternBinding::Tuple(ps) => {
                        ps.iter().for_each(|q| self.pattern_use(q, location))
                    }
                    EnumPatternBinding::Struct(fields, _) => fields
                        .iter()
                        .for_each(|(_, q)| self.pattern_use(q, location)),
                    _ => {}
                }
            }
            Pattern::Tuple(ps) | Pattern::Or(ps) => {
                ps.iter().for_each(|q| self.pattern_use(q, location))
            }
            Pattern::Reference(q) => self.pattern_use(q, location),
            _ => {}
        }
    }

    fn record_use(&mut self, name: &str, ns: Ns, location: &SourceLocation) {
        self.names.push(NameUse {
            module: self.ctx.module,
            name: name.to_string(),
            ns,
            location: location.clone(),
        });
    }

    fn push(&mut self, e: &Expression<'_>, kind: CallKind, callee: String, argc: usize, res: Res) {
        self.push_with_callee(e, e, kind, callee, argc, res)
    }

    fn push_with_callee(
        &mut self,
        e: &Expression<'_>,
        f: &Expression<'_>,
        kind: CallKind,
        callee: String,
        argc: usize,
        res: Res,
    ) {
        let head_bound_here = callee
            .split_once("::")
            .is_some_and(|(head, _)| self.is_local(head));
        self.out.push(CallResolution {
            key: ExprKey(e as *const Expression<'_> as usize),
            callee_key: ExprKey(f as *const Expression<'_> as usize),
            kind,
            callee,
            arg_count: argc,
            enclosing: self.body.owner,
            module: self.body.module,
            location: e.location(),
            res,
            str_args: literal_string_args(e),
            ident_args: ident_args(e),
            calls_value: false,
            receiver: None,
            head_bound_here,
        });
    }

    fn call(
        &mut self,
        call: &Expression<'_>,
        callee: &Expression<'_>,
        argc: usize,
        _loc: &Option<crate::source_map::Location>,
    ) {
        let Expression::Identifier { name, .. } = callee else {
            self.expr(callee);
            self.push(
                call,
                CallKind::Dynamic,
                "<expr>".into(),
                argc,
                Res::Unresolved(Reason::Dynamic),
            );
            return;
        };
        if !name.contains("::") {
            let res = if self.is_local(name) {
                Res::Local(name.clone())
            } else {
                self.name_use(name, &callee.location());
                self.c.resolve_free(&self.ctx, name)
            };
            self.push_with_callee(call, callee, CallKind::Free, name.clone(), argc, res);
            let calls_value = self.is_value(name);
            if let Some(pushed) = self.out.last_mut() {
                pushed.calls_value = calls_value;
            }
            return;
        }
        self.name_use(name, &callee.location());
        let segs: Vec<&str> = name.split("::").collect();
        let res = self.c.resolve_path(&self.ctx, &segs);
        self.push_with_callee(call, callee, CallKind::Path, name.clone(), argc, res);
    }

    /// `fs.write(..)` with `use std::fs` (or a program module `util.save()`): the same call as `fs::write(..)` / `util::save()`,
    /// resolved the same way, so every pass that reads calls (effects, taint) sees one spelling. Only when the receiver is a name
    /// in scope that is not a local, and the path resolves outside the program (std, runtime) or to a function.
    fn module_dot_call(&mut self, e: &Expression<'_>, object: &Expression<'_>, method: &str, argc: usize) -> bool {
        let Expression::Identifier { name, .. } = object else { return false };
        if name.contains("::") || self.is_local(name) || self.c.lookup(self.ctx.module, name, super::Ns::Type).is_empty() {
            return false;
        }
        let res = self.c.resolve_path(&self.ctx, &[name.as_str(), method]);
        let is_module_fn = match &res {
            Res::Unresolved(Reason::External(_)) => true,
            Res::Def(id) => matches!(self.c.defs.get(*id).kind, DefKind::Fn | DefKind::ExternFn),
            _ => false,
        };
        if is_module_fn {
            self.push(e, CallKind::Path, format!("{name}::{method}"), argc, res);
        }
        is_module_fn
    }

    fn method_call(
        &mut self,
        call: &Expression<'_>,
        method: &str,
        argc: usize,
        _loc: &Option<crate::source_map::Location>,
    ) {
        let cands: Vec<_> = self
            .c
            .methods_by_name
            .get(method)
            .into_iter()
            .flatten()
            .copied()
            .filter(|d| {
                let def = self.c.defs.get(*d);
                def.has_self && def.arity == argc && !matches!(def.kind, DefKind::AssocFn { .. })
            })
            .collect();
        let res = if cands.is_empty() {
            Res::Unresolved(Reason::NoMethodCandidate(method.to_string()))
        } else {
            Res::MethodCandidates(cands)
        };
        self.push(call, CallKind::Method, method.to_string(), argc, res);
    }
}

/// Plain string-literal arguments of a call expression (`None` for anything computed or interpolated).
fn literal_string_args(e: &Expression<'_>) -> Vec<Option<String>> {
    use crate::parser::ast::literals::Literal;
    let args = match e {
        Expression::Call { arguments, .. } | Expression::MethodCall { arguments, .. } => arguments,
        _ => return Vec::new(),
    };
    args.iter()
        .map(|(_, a)| match a {
            Expression::Literal { value: Literal::String(s), .. } if !s.contains("${") => Some(s.clone()),
            _ => None,
        })
        .collect()
}

/// Plain identifier arguments of a call expression.
fn ident_args(e: &Expression<'_>) -> Vec<Option<String>> {
    let args = match e {
        Expression::Call { arguments, .. } | Expression::MethodCall { arguments, .. } => arguments,
        _ => return Vec::new(),
    };
    args.iter()
        .map(|(_, a)| match a {
            Expression::Identifier { name, .. } => Some(name.clone()),
            _ => None,
        })
        .collect()
}
