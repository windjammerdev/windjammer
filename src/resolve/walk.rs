//! Phase 3: walk every body, track local bindings, and resolve each call expression.

use super::collect::{Body, BodyCode, Collected};
use super::def::{DefId, DefKind};
use super::lookup::{Found, Ns};
use super::paths::Ctx;
use super::res::{full_path, CallKind, CallResolution, ExprKey, FnRef, OpenTy, Reason, Res};
use super::res::{AmbiguousMethod, ExtensionCall, ExtensionCallKind, OpenTraitCall};
use super::value_types::{Callee, CoreTypes, Held, Scope, Ty, Types};
use crate::parser::ast::core::{EnumPatternBinding, Expression, MatchArm, Pattern, Statement};
use crate::parser::ast::literals::Literal;
use crate::parser::ast::operators::{BinaryOp, UnaryOp};
use crate::parser::Type;
use std::collections::{HashMap, HashSet};

/// What walking the bodies finds.
pub struct Walked {
    pub calls: Vec<CallResolution>,
    pub fn_refs: Vec<FnRef>,
    pub ambiguous_methods: Vec<AmbiguousMethod>,
    pub open_trait_calls: Vec<OpenTraitCall>,
    pub extension_calls: Vec<ExtensionCall>,
}

/// A call's arguments with their labels, as the AST holds them.
type Args<'e> = [(Option<String>, &'e Expression<'e>)];

/// Resolve every call in every collected body.
pub fn resolve_bodies(c: &Collected<'_>, core: &dyn CoreTypes) -> Walked {
    let mut out = Vec::new();
    let mut refs = Vec::new();
    let mut ambiguous = Vec::new();
    let mut open = Vec::new();
    let mut extensions = Vec::new();
    for body in &c.bodies {
        let generics: Vec<String> = body.generics.clone();
        let ctx = Ctx {
            module: body.module,
            impl_idx: body.impl_idx,
            trait_def: body.trait_def,
            generics: &generics,
        };
        let types_of = Types { c, core };
        let mut w = Walker {
            c,
            scope: body_scope(&types_of, body),
            types_of,
            ctx,
            body,
            locals: vec![HashSet::new()],
            types: vec![HashMap::new()],
            out: &mut out,
            refs: &mut refs,
            ambiguous: &mut ambiguous,
            open: &mut open,
            extensions: &mut extensions,
        };
        w.run();
    }
    Walked {
        calls: out,
        fn_refs: refs,
        ambiguous_methods: ambiguous,
        open_trait_calls: open,
        extension_calls: extensions,
    }
}

/// What the callee of a call is.
enum Named {
    /// A closure or a function value, of this type.
    Value(Ty),
    /// What the name resolves to.
    Item(Res),
}

/// `Self` and the type parameters in scope of `body`.
fn body_scope(types: &Types<'_, '_>, body: &Body<'_>) -> Scope {
    let around = match (body.impl_idx, body.trait_def) {
        (Some(i), _) => Some(types.impl_scope(i)),
        (None, Some(t)) => Some(types.trait_scope(t)),
        (None, None) => None,
    };
    let decl = body.owner.and_then(|o| types.c.decls.get(&o));
    let (params, bounds) = decl.map_or((&[][..], &[][..]), |d| {
        (d.type_params.as_slice(), d.where_clause.as_slice())
    });
    types.body_scope(body.module, around, params, bounds, &body.generics)
}

/// The type of a literal. A number's width is decided by what it is used for.
fn literal(value: &Literal) -> Ty {
    match value {
        Literal::String(_) => Ty::Core(Type::String, Vec::new()),
        Literal::Bool(_) => Ty::Core(Type::Bool, Vec::new()),
        Literal::Char(_) => Ty::Core(Type::Custom("char".into()), Vec::new()),
        _ => Ty::Unknown,
    }
}

struct Walker<'w, 'c, 'a> {
    c: &'c Collected<'a>,
    types_of: Types<'w, 'a>,
    /// What the names in a type written in this body mean.
    scope: Scope,
    ctx: Ctx<'w>,
    body: &'w Body<'a>,
    locals: Vec<HashSet<String>>,
    /// The type of each local, per scope like `locals`.
    types: Vec<HashMap<String, Ty>>,
    out: &'w mut Vec<CallResolution>,
    refs: &'w mut Vec<FnRef>,
    ambiguous: &'w mut Vec<AmbiguousMethod>,
    open: &'w mut Vec<OpenTraitCall>,
    extensions: &'w mut Vec<ExtensionCall>,
}

impl<'w, 'c, 'a> Walker<'w, 'c, 'a> {
    fn run(&mut self) {
        for p in self.body.params {
            // `self` in an impl's method is the impl's type; in a trait's default method it has what the trait declares
            let ty = match p.name == "self" {
                true => self.written(&Type::Custom("Self".into())),
                false => self.written(&p.type_),
            };
            self.bind(&p.name);
            match &p.pattern {
                Some(pat) => self.bind_pattern(pat, &ty),
                None => self.set_type(&p.name, ty),
            }
        }
        match &self.body.code {
            BodyCode::Stmts(stmts) => self.block(stmts),
            BodyCode::Expr(e) => self.expr(e),
        };
    }

    /// The type `t` written in this body.
    fn written(&self, t: &Type) -> Ty {
        self.types_of.written(&self.scope, t)
    }

    fn bind(&mut self, name: &str) {
        if let Some(top) = self.locals.last_mut() {
            top.insert(name.to_string());
        }
        if let Some(top) = self.types.last_mut() {
            top.insert(name.to_string(), Ty::Unknown);
        }
    }

    fn set_type(&mut self, name: &str, ty: Ty) {
        if let Some(top) = self.types.last_mut() {
            top.insert(name.to_string(), ty);
        }
    }

    fn local_type(&self, name: &str) -> Ty {
        let innermost = self.types.iter().rev().find_map(|m| m.get(name));
        innermost.cloned().unwrap_or(Ty::Unknown)
    }

    /// More is known of what `e` holds, when it is a local (`let mut rows = []`, then `rows.push(row)`).
    fn learn(&mut self, e: &Expression<'_>, ty: Ty) {
        let Expression::Identifier { name, .. } = e else {
            return;
        };
        if let Some(known) = self.types.iter_mut().rev().find_map(|m| m.get_mut(name)) {
            *known = std::mem::replace(known, Ty::Unknown).or(ty);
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

    /// `x.m(..)` where the type of `x` (whatever expression it is) has no inherent `m` and two traits in scope provide
    /// one (E0034).
    fn check_ambiguous(
        &mut self,
        call: &Expression<'_>,
        object: &Expression<'_>,
        of: &Ty,
        method: &str,
    ) {
        let ty = match of {
            Ty::Def(ty, _) => *ty,
            // the type is not one the program declares: the running program knows it
            _ => return self.open_call(call, object, method),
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

    fn scoped<R>(&mut self, f: impl FnOnce(&mut Self) -> R) -> R {
        self.locals.push(HashSet::new());
        self.types.push(HashMap::new());
        let result = f(self);
        self.types.pop();
        self.locals.pop();
        result
    }

    /// The type of a block's value: its last statement's.
    fn block(&mut self, stmts: &[&Statement<'_>]) -> Ty {
        self.scoped(|w| stmts.iter().fold(Ty::Unknown, |_, s| w.stmt(s)))
    }

    /// The type of the value a statement at the end of a block gives. The arms of an `if` or a `match` give one type: what
    /// one arm does not fix (`None => return`), another does.
    fn stmt(&mut self, s: &Statement<'_>) -> Ty {
        match s {
            Statement::Let {
                pattern,
                value,
                else_block,
                type_,
                ..
            } => {
                let written = type_.as_ref().map_or(Ty::Unknown, |t| self.written(t));
                let ty = written.clone().or(self.expr_as(value, &written));
                if let Some(eb) = else_block {
                    self.block(eb);
                }
                self.bind_pattern(pattern, &ty);
            }
            Statement::Const {
                name, value, type_, ..
            }
            | Statement::Static {
                name, value, type_, ..
            } => {
                self.expr(value);
                let ty = self.written(type_);
                self.bind(name);
                self.set_type(name, ty);
            }
            Statement::Assignment { target, value, .. } => {
                self.expr(target);
                let ty = self.expr(value);
                self.learn(target, ty);
            }
            Statement::Return { value, .. } => {
                if let Some(v) = value {
                    self.expr(v);
                }
            }
            Statement::Expression { expr, .. } => return self.expr(expr),
            Statement::If {
                condition,
                then_block,
                else_block,
                ..
            } => {
                self.expr(condition);
                let then = self.block(then_block);
                return match else_block {
                    Some(eb) => then.or(self.block(eb)),
                    None => Ty::Unknown,
                };
            }
            Statement::Match { value, arms, .. } => {
                let of = self.expr(value);
                return arms
                    .iter()
                    .fold(Ty::Unknown, |ty, arm| ty.or(self.arm(arm, &of)));
            }
            Statement::For {
                pattern,
                iterable,
                body,
                ..
            } => {
                let over = self.expr(iterable);
                let element = self.types_of.iterated(&over);
                self.scoped(|w| {
                    w.bind_pattern(pattern, &element);
                    w.block(body);
                });
            }
            Statement::While {
                condition, body, ..
            } => {
                self.expr(condition);
                self.block(body);
            }
            Statement::Loop { body, .. } => {
                self.block(body);
            }
            Statement::Defer { statement, .. } => {
                self.stmt(statement);
            }
            Statement::Use { path, alias, .. } => self.bind_body_use(path, alias.as_deref()),
            Statement::Break { .. } | Statement::Continue { .. } => {}
        }
        Ty::Unknown
    }

    /// `use a::b::f` / `use a::b::{f, g}` / `use a::f as h` inside a body: the names are in scope for the rest of the block.
    fn bind_body_use(&mut self, path: &[String], alias: Option<&str>) {
        let joined = path.join("::");
        if let Some((_, names)) = joined.split_once("::{") {
            for n in names
                .trim_end_matches('}')
                .split(',')
                .map(str::trim)
                .filter(|n| !n.is_empty())
            {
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
        self.set_type(name, Ty::Item);
    }

    /// `name` is a parameter or a binding of the body, not an item that a `use` in the body names.
    fn is_value(&self, name: &str) -> bool {
        let ty = self.types.iter().rev().find_map(|scope| scope.get(name));
        self.is_local(name) && ty != Some(&Ty::Item)
    }

    /// A match arm over a value of type `of`; the type of the arm's value.
    fn arm(&mut self, arm: &MatchArm<'_>, of: &Ty) -> Ty {
        self.scoped(|w| {
            w.bind_pattern(&arm.pattern, of);
            if let Some(g) = arm.guard {
                w.expr(g);
            }
            w.expr(arm.body)
        })
    }

    /// Bind the names of `p`, matched against a value of type `of`: `x` is the value, `(a, b)` its parts, `Some(x)` what it
    /// holds.
    fn bind_pattern(&mut self, p: &Pattern<'_>, of: &Ty) {
        match p {
            Pattern::Identifier(n)
            | Pattern::Ref(n)
            | Pattern::RefMut(n)
            | Pattern::MutBinding(n) => {
                self.bind(n);
                self.set_type(n, of.clone());
            }
            Pattern::Tuple(ps) => self.bind_parts(ps, |w, i| w.types_of.field(of, &i.to_string())),
            Pattern::Or(ps) => ps.iter().for_each(|q| self.bind_pattern(q, of)),
            Pattern::Reference(q) => self.bind_pattern(q, of),
            Pattern::EnumVariant(name, b) => {
                let held = self.types_of.payload(&self.scope, of, name);
                self.bind_payload(b, &held);
            }
            Pattern::Wildcard | Pattern::Literal(_) | Pattern::Range { .. } => {}
        }
    }

    fn bind_parts(&mut self, ps: &[Pattern<'_>], part: impl Fn(&Self, usize) -> Ty) {
        for (i, q) in ps.iter().enumerate() {
            let ty = part(self, i);
            self.bind_pattern(q, &ty);
        }
    }

    fn bind_payload(&mut self, b: &EnumPatternBinding<'_>, held: &Held) {
        match b {
            EnumPatternBinding::Single(n) => {
                self.bind(n);
                self.set_type(n, held.placed(0));
            }
            EnumPatternBinding::Tuple(ps) => self.bind_parts(ps, |_, i| held.placed(i)),
            EnumPatternBinding::Struct(fields, _) => {
                for (field, q) in fields {
                    self.bind_pattern(q, &held.named(field));
                }
            }
            EnumPatternBinding::None | EnumPatternBinding::Wildcard => {}
        }
    }

    /// Walk the arguments of a call of `callee`; the type of the call's value.
    fn arguments(&mut self, callee: Option<Callee>, args: &Args<'_>) -> (Ty, Option<Ty>) {
        let mut callee = callee;
        let mut first = None;
        for (i, (label, a)) in args.iter().enumerate() {
            let label = label.as_deref();
            let expected = callee
                .as_ref()
                .map_or(Ty::Unknown, |c| self.types_of.expected(c, i, label));
            let got = self.expr_as(a, &expected);
            if let Some(c) = &mut callee {
                self.types_of.given(c, i, label, &got);
            }
            first.get_or_insert(got);
        }
        (
            callee.map_or(Ty::Unknown, |c| self.types_of.result(c)),
            first,
        )
    }

    /// `e` where a value of type `expected` stands: a closure's parameters have the types its taker declares.
    fn expr_as(&mut self, e: &Expression<'_>, expected: &Ty) -> Ty {
        match (e, expected) {
            (
                Expression::Closure {
                    parameters, body, ..
                },
                Ty::Callable(takes, _),
            ) => self.closure(parameters, body, takes),
            _ => self.expr(e),
        }
    }

    fn closure(&mut self, parameters: &[String], body: &Expression<'_>, takes: &[Ty]) -> Ty {
        self.scoped(|w| {
            let mut taken = Vec::new();
            for (i, p) in parameters.iter().enumerate() {
                // a typed parameter is written `name: type` (`f: fn(int) -> int`), a taken-apart one `(a, b)`
                let (name, written) = p
                    .split_once(':')
                    .map_or((p.as_str(), None), |(n, t)| (n, Some(t.trim())));
                let expected = takes.get(i).cloned().unwrap_or(Ty::Unknown);
                let ty = match written {
                    Some(t) => w
                        .types_of
                        .named(&w.scope, t.trim_start_matches(['&', ' ']), &[])
                        .or(expected),
                    None => expected,
                };
                match p.trim().strip_prefix('(').and_then(|p| p.strip_suffix(')')) {
                    Some(parts) => {
                        for (i, n) in parts.split(',').enumerate() {
                            let part = w.types_of.field(&ty, &i.to_string());
                            w.bind_name(n, part);
                        }
                    }
                    None => w.bind_name(name, ty.clone()),
                }
                taken.push(ty);
            }
            let gives = w.expr(body);
            Ty::Callable(taken, Box::new(gives))
        })
    }

    fn bind_name(&mut self, written: &str, ty: Ty) {
        let name = written.trim().trim_start_matches("mut ").trim();
        self.bind(name);
        self.set_type(name, ty);
    }

    /// Resolve the calls in `e`. Gives the type of its value, where the declarations fix it.
    fn expr(&mut self, e: &Expression<'_>) -> Ty {
        match e {
            Expression::Call {
                function,
                arguments,
                location,
            } => {
                let callee = self.call(e, function, arguments.len(), location);
                let written = match function {
                    Expression::Identifier { name, .. } => name,
                    _ => "",
                };
                self.call_value(callee, written, arguments)
            }
            Expression::MethodCall {
                object,
                method,
                arguments,
                location,
                ..
            } => {
                if let Some(res) = self.module_dot_call(e, object, method, arguments.len()) {
                    return self.call_value(Named::Item(res), method, arguments);
                }
                let of = match object {
                    // `7.put(c)`: a number that nothing else gives a type is an `int` or a `float`
                    Expression::Literal {
                        value: Literal::Int(_),
                        ..
                    } => Ty::Core(Type::Int, Vec::new()),
                    Expression::Literal {
                        value: Literal::Float(_),
                        ..
                    } => Ty::Core(Type::Float, Vec::new()),
                    _ => self.expr(object),
                };
                self.check_ambiguous(e, object, &of, method);
                self.method_call(e, method, arguments.len(), location);
                let ty = self.types_of.receiver(&of, method);
                let names_module =
                    matches!(object, Expression::Identifier { name, .. } if !self.is_value(name));
                if let Some(call) = self
                    .out
                    .last_mut()
                    .filter(|_| ty.is_some() || !names_module)
                {
                    call.receiver = Some((ExprKey(*object as *const Expression<'_> as usize), ty));
                }
                self.method_value(object, of, method, arguments)
            }
            Expression::Closure {
                parameters, body, ..
            } => self.closure(parameters, body, &[]),
            Expression::Block { statements, .. } => self.block(statements),
            Expression::Identifier { name, .. } if self.is_local(name) => self.local_type(name),
            Expression::Identifier { name, .. } => self.fn_ref(e, name),
            _ => self.expr_children(e),
        }
    }

    /// The type of `of.method(args)`.
    fn method_value(
        &mut self,
        object: &Expression<'_>,
        of: Ty,
        method: &str,
        args: &Args<'_>,
    ) -> Ty {
        let Some(mut callee) = self.types_of.method(&of, method) else {
            self.arguments(None, args);
            return self.types_of.undeclared_method(of, method);
        };
        for (i, (label, a)) in args.iter().enumerate() {
            let expected = self.types_of.expected(&callee, i, label.as_deref());
            let got = self.expr_as(a, &expected);
            self.types_of.given(&mut callee, i, label.as_deref(), &got);
        }
        let refined = self.types_of.refined(&of, &callee);
        self.learn(object, refined);
        self.types_of.result(callee)
    }

    fn expr_children(&mut self, e: &Expression<'_>) -> Ty {
        match e {
            Expression::Literal { value, .. } => return literal(value),
            Expression::Binary {
                left, op, right, ..
            } => {
                let ty = self.expr(left);
                self.expr(right);
                return match (op, ty) {
                    (
                        BinaryOp::Eq
                        | BinaryOp::Ne
                        | BinaryOp::Lt
                        | BinaryOp::Le
                        | BinaryOp::Gt
                        | BinaryOp::Ge
                        | BinaryOp::And
                        | BinaryOp::Or,
                        _,
                    ) => Ty::Core(Type::Bool, Vec::new()),
                    // arithmetic on numbers and text gives what its operands are
                    (
                        _,
                        Ty::Core(
                            t @ (Type::Int | Type::Int32 | Type::Uint | Type::Float | Type::String),
                            args,
                        ),
                    ) => Ty::Core(t, args),
                    _ => Ty::Unknown,
                };
            }
            Expression::Unary { op, operand, .. } => {
                let ty = self.expr(operand);
                if matches!(op, UnaryOp::Ref | UnaryOp::MutRef | UnaryOp::Deref) {
                    return ty;
                }
            }
            Expression::FieldAccess { object, field, .. } => {
                let of = self.expr(object);
                return self.types_of.field(&of, field);
            }
            Expression::StructLiteral { name, fields, .. } => {
                let (ty, callee) = self.types_of.literal(&self.scope, name);
                let Some(mut callee) = callee else {
                    fields.iter().for_each(|(_, v)| {
                        self.expr(v);
                    });
                    return ty;
                };
                for (i, (field, v)) in fields.iter().enumerate() {
                    let expected = self.types_of.expected(&callee, i, Some(field));
                    let got = self.expr_as(v, &expected);
                    self.types_of.given(&mut callee, i, Some(field), &got);
                }
                return ty.or(self.types_of.result(callee));
            }
            Expression::MapLiteral { pairs, .. } => pairs.iter().for_each(|(k, v)| {
                self.expr(k);
                self.expr(v);
            }),
            Expression::Range { start, end, .. } => {
                self.expr(start);
                self.expr(end);
            }
            Expression::Cast { expr, type_, .. } => {
                self.expr(expr);
                return self.written(type_);
            }
            Expression::TryOp { expr, .. } => {
                let of = self.expr(expr);
                return self.types_of.unwrapped(&of);
            }
            Expression::Scope { body: expr, .. } => return self.expr(expr),
            Expression::Await { expr, .. }
            | Expression::AsyncCall { expr, .. }
            | Expression::SpawnCall { expr, .. } => {
                self.expr(expr);
            }
            Expression::Index { object, index, .. } => {
                let of = self.expr(object);
                self.expr(index);
                return match index {
                    Expression::Range { .. } => of,
                    _ => self.types_of.indexed(&of),
                };
            }
            Expression::Tuple { elements, .. } => {
                return Ty::Tuple(elements.iter().map(|x| self.expr(x)).collect());
            }
            Expression::Array { elements, .. } => return Ty::vec(self.elements(elements)),
            Expression::MacroInvocation { name, args, .. } => {
                let element = self.elements(args);
                if name == "vec" {
                    return Ty::vec(element);
                }
            }
            Expression::Select { arms, .. } => {
                for a in arms {
                    if let Some(s) = a.source {
                        self.expr(s);
                    }
                    self.scoped(|w| {
                        w.bind_pattern(&a.pattern, &Ty::Unknown);
                        w.expr(a.body);
                    });
                }
            }
            _ => {}
        }
        Ty::Unknown
    }

    /// The one type of all elements of a list.
    fn elements(&mut self, elements: &[&Expression<'_>]) -> Ty {
        elements
            .iter()
            .fold(Ty::Unknown, |ty, x| ty.or(self.expr(x)))
    }

    /// A free function or `mod::f` used as a value.
    fn fn_ref(&mut self, e: &Expression<'_>, name: &str) -> Ty {
        let res = if name.contains("::") {
            let segs: Vec<&str> = name.split("::").collect();
            self.c.resolve_path(&self.ctx, &segs)
        } else {
            self.c.resolve_free(&self.ctx, name)
        };
        match res {
            Res::Def(id) => {
                if matches!(self.c.defs.get(id).kind, DefKind::Fn | DefKind::ExternFn) {
                    self.refs.push(FnRef {
                        enclosing: self.body.owner,
                        def: id,
                        location: e.location(),
                    });
                }
                self.types_of.item(id)
            }
            Res::Prim(name) => Ty::constructed(&name, Ty::Unknown).unwrap_or(Ty::Unknown),
            _ => Ty::Unknown,
        }
    }

    fn push(&mut self, e: &Expression<'_>, kind: CallKind, callee: String, argc: usize, res: Res) {
        self.push_with_callee(e, e, kind, callee, argc, res)
    }

    fn push_with_callee(&mut self, e: &Expression<'_>, f: &Expression<'_>, kind: CallKind, callee: String, argc: usize, res: Res) {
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
        });
    }

    fn call(
        &mut self,
        call: &Expression<'_>,
        callee: &Expression<'_>,
        argc: usize,
        _loc: &Option<crate::source_map::Location>,
    ) -> Named {
        let Expression::Identifier { name, .. } = callee else {
            let value = self.expr(callee);
            self.push(
                call,
                CallKind::Dynamic,
                "<expr>".into(),
                argc,
                Res::Unresolved(Reason::Dynamic),
            );
            return Named::Value(value);
        };
        if !name.contains("::") {
            let res = if self.is_local(name) {
                Res::Local(name.clone())
            } else {
                self.c.resolve_free(&self.ctx, name)
            };
            self.push_with_callee(
                call,
                callee,
                CallKind::Free,
                name.clone(),
                argc,
                res.clone(),
            );
            let calls_value = self.is_value(name);
            if let Some(pushed) = self.out.last_mut() {
                pushed.calls_value = calls_value;
            }
            return match res {
                Res::Local(_) => Named::Value(self.local_type(name)),
                res => Named::Item(res),
            };
        }
        let segs: Vec<&str> = name.split("::").collect();
        let res = self.c.resolve_path(&self.ctx, &segs);
        self.push_with_callee(
            call,
            callee,
            CallKind::Path,
            name.clone(),
            argc,
            res.clone(),
        );
        Named::Item(res)
    }

    /// The type of a call's value, its arguments walked.
    fn call_value(&mut self, callee: Named, written: &str, args: &Args<'_>) -> Ty {
        let res = match callee {
            Named::Value(Ty::Callable(takes, gives)) => {
                for (i, (_, a)) in args.iter().enumerate() {
                    self.expr_as(a, takes.get(i).unwrap_or(&Ty::Unknown));
                }
                return *gives;
            }
            Named::Value(_) => Res::Unresolved(Reason::Dynamic),
            Named::Item(res) => res,
        };
        let (path, outside) = match res {
            Res::Def(id) => return self.arguments(self.types_of.function(id), args).0,
            Res::Prim(path) => (path, false),
            Res::Unresolved(Reason::External(path)) => {
                let segs: Vec<String> = written.split("::").map(str::to_string).collect();
                let imported = self.types_of.imported(self.ctx.module, &segs);
                (
                    imported.map_or_else(|| full_path(&path, written), |p| p.join("::")),
                    true,
                )
            }
            _ => return self.arguments(None, args).0,
        };
        match self.types_of.core_function(&path) {
            Some(callee) => self.arguments(Some(callee), args).0,
            None if self.types_of.pointer_made_by(&path, Ty::Unknown).is_some() => {
                let (_, first) = self.arguments(None, args);
                self.types_of
                    .pointer_made_by(&path, first.unwrap_or(Ty::Unknown))
                    .unwrap_or(Ty::Unknown)
            }
            None => {
                let (_, first) = self.arguments(None, args);
                match outside {
                    true => Ty::Open(OpenTy::ResultOf(path)),
                    false => {
                        Ty::constructed(&path, first.unwrap_or(Ty::Unknown)).unwrap_or(Ty::Unknown)
                    }
                }
            }
        }
    }

    /// `fs.write(..)` with `use std::fs` (or a program module `util.save()`): the same call as `fs::write(..)` / `util::save()`,
    /// resolved the same way, so every pass that reads calls (effects, taint) sees one spelling. Only when the receiver is a name
    /// in scope that is not a local, and the path resolves outside the program (std, runtime) or to a function.
    fn module_dot_call(
        &mut self,
        e: &Expression<'_>,
        object: &Expression<'_>,
        method: &str,
        argc: usize,
    ) -> Option<Res> {
        let Expression::Identifier { name, .. } = object else {
            return None;
        };
        if name.contains("::")
            || self.is_local(name)
            || self
                .c
                .lookup(self.ctx.module, name, super::Ns::Type)
                .is_empty()
        {
            return None;
        }
        let res = self.c.resolve_path(&self.ctx, &[name.as_str(), method]);
        let is_module_fn = match &res {
            Res::Unresolved(Reason::External(_)) => true,
            Res::Def(id) => matches!(self.c.defs.get(*id).kind, DefKind::Fn | DefKind::ExternFn),
            _ => false,
        };
        if is_module_fn {
            self.push(
                e,
                CallKind::Path,
                format!("{name}::{method}"),
                argc,
                res.clone(),
            );
        }
        is_module_fn.then_some(res)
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
