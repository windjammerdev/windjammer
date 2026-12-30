//! Pure-helper inline (stage S1 of `docs/design/interp-inline-callee.md`), on by default; `WJ_JIT_INLINE_PURE=0`
//! turns it off (nothing here runs and no unit changes). Independent of the step-call inline (`WJ_JIT_INLINE_STEP`).
//! Soundness: `docs/design/interp-soundness/inline-step.md`, section "Pure helpers (S1)".
//!
//! A call of a module function in expression position (`s += get(v, i)`) is lowered into the unit as its value: the
//! callee's `let`s, early returns (`lower_value.rs`) and tail expression, in a frame of its own (`Lo::frames`), exactly as `lower_struct::inline_call`
//! inlines a pure method. Which function: the one the closure compiler resolved for this call (`Reg::call`, registered
//! with this switch or the step switch on); a local of that name in scope makes it a call of the local, which is never registered.
//! Facts only, no names. The callee must be pure by construction: its body is `let`s, `if`s, `return`s and a tail that machine code
//! lowers (no statement that stores, no loop, no call other than another registered pure one), it mutates no
//! parameter (`param_mutation`), it has a declared return type (a scalar, or a struct of scalars), no type parameters, decorators, `self`,
//! `async` or `extern`, and every parameter is a plain name.
//!
//! Binding, as the walker binds: a scalar argument is any expression machine code lowers, coerced to the parameter
//! type (`coerce_param`); a struct local passed by value binds a copy of its fields; a vector, map or struct handle
//! of the caller binds the parameter to the caller's own slot (a shared read: the callee mutates no parameter). A
//! vector is the one handle the walker may change at the call: it retags or rebuilds the vector when its FIRST
//! element is an untyped literal (`expr.rs::retag_arg`, `coerce.rs::needs_coerce`), so every call checks that it is
//! not (`rt::vec_bind_ok`); otherwise the unit leaves at the caller statement and the closure engine makes the call.
//! Inside a loop that keeps the vector invariant the check runs once per run of the loop (`hoist.rs::vec_guard`).
//!
//! Exits. The callee has no statement that stores, so at any exit inside it nothing the program sees has changed
//! since the caller statement began: the exit resumes AT THE CALLER STATEMENT (the statement path is the caller's),
//! which the closure engine runs again with the real call, as for an inlined method (interp-soundness/p3.md). The
//! depth check the call stands for is the unit-entry stack check that `inline_call` already uses (`osr::execute`).
//! Counter `inlinepure` (units with at least one pure inline); `nofast-inlinepure` (debug builds) leaves the call to
//! the closures. Test-only mutants: `pureshadow` (callee found by name in the module), `puremut` (a mutated
//! parameter is not refused), `purestore` (a callee that stores is inlined), `pureguard` (no first-element check on a vector argument).

use super::kinds::Class;
use super::lower::{Bind, Lo, Val, E};
use super::lower_struct::Out;
use crate::interpreter::engine::FuncDef;
use crate::parser::{Expression, Pattern, Type};
use std::rc::Rc;

/// How an argument binds its parameter.
enum Arg {
    Scalar(Val),
    Struct(super::lower_struct::VVal),
    Handle(usize, Class),
}

impl Lo<'_, '_> {
    /// `f(args)` in expression position, inlined; `None` leaves the expression (and so its statement) to the closures.
    pub(super) fn pure_call(&mut self, e: E) -> Option<Val> {
        match self.pure_out(e)? {
            Out::Scalar(v) => Some(v),
            Out::Struct(_) => self
                .pure_refused(e, "a struct result where a number is used")
                .and(None),
        }
    }

    /// The function a call names, when machine code may inline it: the one the closure compiler resolved for this call,
    /// inside a helper the function of that name in the helper's module (as the closure compiler resolves it), or the associated function `Type::name` of a struct the program declares (a call of it is never a local's).
    fn pure_callee(&mut self, e: E) -> Option<Rc<FuncDef>> {
        let Expression::Call {
            function: Expression::Identifier { name, location },
            ..
        } = e
        else {
            return None;
        };
        if let Some(c) = self.reg().call(e) {
            return Some(c.site.f.clone());
        }
        let Some((ty, _)) = name.split_once("::") else {
            // inside a helper: a function of its module, unless a local of the helper has the name
            let g = self.callees.last()?;
            return if self.lookup(name).is_none() {
                self.it.modules[g.module].funcs.get(name.as_str()).cloned()
            } else {
                None
            };
        };
        // only where the name can mean one thing: no two types of one name, no alias, no type parameter
        if !self.it.dup_types.is_empty()
            || !self.it.structs.contains_key(ty)
            || self.it.type_aliases.contains_key(ty)
            || !self.it.scope.tparams.is_empty()
        {
            return None;
        }
        let segs: Vec<&str> = name.split("::").collect();
        // resolved as the walker resolves it, in the module the call is written in; the modules a function-body `use`
        // makes of the same file must agree
        let file = &location.as_ref()?.file;
        let modules: Vec<usize> = (0..self.it.modules.len())
            .filter(|m| self.it.modules[*m].file == *file)
            .collect();
        let mut found: Option<Rc<FuncDef>> = None;
        for m in modules {
            match self.it.resolve_in(m, &segs) {
                Ok(Some(crate::interpreter::call::Resolved::Func(f)))
                    if f.self_ty.as_deref() == Some(ty) && f.bound_trait.is_none() =>
                {
                    match &found {
                        Some(g) if !Rc::ptr_eq(g, &f) => return None,
                        _ => found = Some(f),
                    }
                }
                _ => return None,
            }
        }
        found
    }

    /// The struct the program declares that the function `e` calls returns, if it does. `pure_callee` decides which
    /// function it is; here only what that one would give.
    pub(super) fn call_struct(&self, e: E) -> Option<Rc<str>> {
        if !self.it.jit_inline_pure {
            return None;
        }
        if let Some(c) = self.reg().call(e) {
            return self.returned_struct(&c.site.f);
        }
        let Expression::Call {
            function: Expression::Identifier { name, .. },
            ..
        } = e
        else {
            return None;
        };
        match name.split_once("::") {
            Some((ty, m)) if self.it.structs.contains_key(ty) => {
                self.returned_struct(self.it.methods.get(&(ty.to_string(), m.to_string()))?)
            }
            Some(_) => None,
            None if self.lookup(name).is_some() => None,
            None => self.returned_struct(
                self.it.modules[self.callees.last()?.module]
                    .funcs
                    .get(name.as_str())?,
            ),
        }
    }

    /// `f(args)` inlined, a scalar or a struct.
    pub(super) fn pure_out(&mut self, e: E) -> Option<Out> {
        if !self.it.jit_inline_pure || self.it.fast_off("inlinepure") {
            return None;
        }
        let Expression::Call {
            function: Expression::Identifier { name, .. },
            arguments,
            ..
        } = e
        else {
            return None;
        };
        let f = match self.pure_callee(e) {
            Some(f) => f,
            None if super::kinds::mutant(self.it, "pureshadow") => self.it.modules[self.it.scope.module].funcs.get(name.as_str())?.clone(),
            None => return self.pure_refused(e, "the call site is not a registered module-function call (a local of that name, or not recorded)"),
        };
        if let Some(why) = self.pure_shape(&f, arguments) {
            return self.pure_refused(e, why);
        }
        if self.callees.iter().any(|g| Rc::ptr_eq(g, &f)) {
            return self.pure_refused(e, "a recursive call");
        }
        if self.frames.len() >= super::lower_struct::MAX_INLINE {
            return self.pure_refused(e, "inline depth");
        }
        let mutated = self.it.param_mutation(&f);
        if mutated.iter().any(|m| *m) && !super::kinds::mutant(self.it, "puremut") && !super::kinds::mutant(self.it, "purestore") {
            return self.pure_refused(e, "the callee mutates a parameter");
        }
        // arguments in the caller's frame, left to right, bound as the callee binds them
        let mut bound: Vec<(&'static str, Arg)> = Vec::new();
        for (p, (_, a)) in f.params.iter().zip(arguments.iter()) {
            let arg = match a {
                Expression::Identifier { name, .. } if matches!(self.lookup(name), Some(Bind::Handle(..))) => match self.lookup(name) {
                    Some(Bind::Handle(slot, c @ Class::Vec(_))) if self.vec_param(&p.type_) => Arg::Handle(*slot, c.clone()),
                    Some(Bind::Handle(slot, c @ (Class::Map(_) | Class::Struct(_)))) => Arg::Handle(*slot, c.clone()),
                    _ => return self.pure_refused(e, "a handle argument this inline does not bind (opaque, or a vector the parameter type converts)"),
                },
                a if self.struct_valued(a) => Arg::Struct(self.vexpr(a)?),
                a => Arg::Scalar(self.coerce_param(a, &p.type_)?),
            };
            bound.push((p.name.as_str(), arg));
        }
        // the walker changes a vector argument at the call only when its first element is an untyped literal
        for (_, arg) in &bound {
            if let Arg::Handle(slot, Class::Vec(_)) = arg {
                if !super::kinds::mutant(self.it, "pureguard") {
                    self.vec_guard(*slot);
                }
            }
        }
        let base = self.scope_count();
        self.frames.push(base);
        self.callees.push(f.clone());
        self.push_scope();
        for (n, arg) in bound {
            match arg {
                Arg::Scalar(x) => {
                    let id = self.new_var(super::lower::NO_SLOT, x.ty, true);
                    self.def(id, x.v);
                    self.bind(n, Bind::Var(id));
                }
                Arg::Struct(v) => {
                    self.bind_struct(n, v, super::lower::NO_SLOT);
                }
                Arg::Handle(slot, c) => self.bind(n, Bind::Handle(slot, c)),
            }
        }
        let r = self.inline_body(&f);
        while self.scope_count() > base {
            self.pop_scope();
        }
        self.frames.pop();
        self.callees.pop();
        match r {
            Some(v) => {
                self.pureinl = true;
                Some(v)
            }
            None => self.pure_refused(e, "a callee statement or expression outside the subset"),
        }
    }

    /// Why `f` is not a pure helper machine code can inline from its declaration alone (`None`: it may be).
    fn pure_shape(&self, f: &Rc<FuncDef>, args: &[(Option<String>, E)]) -> Option<&'static str> {
        if f.ret.is_none() {
            return Some("no return value");
        }
        if !f.type_params.is_empty() || !f.decorators.is_empty() || f.is_async || f.is_extern {
            return Some("type parameters, decorators, async or extern");
        }
        if f.params.len() != args.len() || args.iter().any(|(l, _)| l.is_some()) {
            return Some("arity or a labeled argument");
        }
        if f.params.iter().any(|p| p.name == "self" || !matches!(p.pattern, None | Some(Pattern::Identifier(_)))) {
            return Some("a parameter that is not a plain name");
        }
        None
    }

    /// Does binding a vector to a parameter of type `t` keep it a vector (`coerce` rebuilds at most its elements, which
    /// `rt::vec_bind_ok` rules out)? A vector passed to a string, option, result or set/map type is converted instead.
    fn vec_param(&self, t: &Type) -> bool {
        match self.it.resolve_alias(t) {
            Type::Reference(t) | Type::MutableReference(t) => self.vec_param(t),
            Type::Vec(_) | Type::Array(..) => true,
            _ => false,
        }
    }

    fn pure_refused(&mut self, e: E, why: &str) -> Option<Out> {
        if self.it.jit_debug {
            // the callee name's location (the call expression's own is where the parser finished it)
            let at = match e {
                Expression::Call { function: Expression::Identifier { location: Some(l), .. }, .. } => format!("{}:{}", l.file.display(), l.line),
                _ => String::new(),
            };
            eprintln!("[jit] call at {at}: not inlined (pure helper): {why}");
        }
        None
    }
}
