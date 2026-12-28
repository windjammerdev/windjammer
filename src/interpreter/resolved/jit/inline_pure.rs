//! Pure-helper inline (stage S1 of `docs/design/interp-inline-callee.md`), on by default; `WJ_JIT_INLINE_PURE=0`
//! turns it off (nothing here runs and no unit changes). Independent of the step-call inline (`WJ_JIT_INLINE_STEP`).
//! Soundness: `docs/design/interp-soundness/inline-step.md`, section "Pure helpers (S1)".
//!
//! A call of a module function in expression position (`s += get(v, i)`) is lowered into the unit as its value: the
//! callee's `let`s and tail expression, in a frame of its own (`Lo::frames`), exactly as `lower_struct::inline_call`
//! inlines a pure method. Which function: the one the closure compiler resolved for this call (`Reg::call`, registered
//! with this switch or the step switch on); a local of that name in scope makes it a call of the local, which is never registered.
//! Facts only, no names. The callee must be pure by construction: its body is `let`s and a tail that machine code
//! lowers (no statement that stores, no loop, no call other than another registered pure one), it mutates no
//! parameter (`param_mutation`), it has a declared scalar return type, no type parameters, decorators, `self`,
//! `async` or `extern`, and every parameter is a plain name.
//!
//! Binding, as the walker binds: a scalar argument is any expression machine code lowers, coerced to the parameter
//! type (`coerce_param`); a struct local passed by value binds a copy of its fields; a vector, map or struct handle
//! of the caller binds the parameter to the caller's own slot (a shared read: the callee mutates no parameter). A
//! vector is the one handle the walker may change at the call: it retags or rebuilds the vector when its FIRST
//! element is an untyped literal (`expr.rs::retag_arg`, `coerce.rs::needs_coerce`). For a vector of integers bound to
//! `int`/`i64` elements, or of floats bound to `f64` ones, that changes no value (`Lo::wide`), so nothing is checked.
//! For every other binding each call checks that it is not (`rt::vec_bind_ok`); otherwise the unit leaves at the caller statement and the closure engine makes the call.
//! Inside a loop that keeps the vector invariant the check runs once per run of the loop (`hoist.rs::vec_guard`).
//!
//! Exits. The callee has no statement that stores, so at any exit inside it nothing the program sees has changed
//! since the caller statement began: the exit resumes AT THE CALLER STATEMENT (the statement path is the caller's),
//! which the closure engine runs again with the real call, as for an inlined method (interp-soundness/p3.md). The
//! depth check the call stands for is the unit-entry stack check that `inline_call` already uses (`osr::execute`).
//! Counter `inlinepure` (units with at least one pure inline); `nofast-inlinepure` (debug builds) leaves the call to
//! the closures. Test-only mutants: `pureshadow` (callee found by name in the module), `puremut` (a mutated
//! parameter is not refused), `purestore` (a callee that stores is inlined), `pureguard` (no first-element check on a vector argument),
//! `widekind` (a vector binds with no guard whatever the number kind of its elements).

use super::kinds::{Class, Elem, Ty};
use super::lower::{Bind, Lo, Val, E};
use super::lower_struct::Out;
use crate::interpreter::engine::FuncDef;
use crate::interpreter::int::IntTy;
use crate::interpreter::value::{type_is_float, FloatTy};
use crate::parser::{Expression, Pattern, Type};
use std::rc::Rc;

/// How an argument binds its parameter.
enum Arg {
    Scalar(Val),
    Struct(super::lower_struct::VVal),
    Handle(usize, Class),
    /// A vector whose numbers are of the parameter's own kind, so its untyped literals keep their values (`wide`): no guard.
    Wide(usize, Class),
}

impl Lo<'_, '_> {
    /// `f(args)` in expression position, inlined; `None` leaves the expression (and so its statement) to the closures.
    pub(super) fn pure_call(&mut self, e: E) -> Option<Val> {
        if !self.it.jit_inline_pure || self.it.fast_off("inlinepure") {
            return None;
        }
        let Expression::Call { function: Expression::Identifier { name, .. }, arguments, .. } = e else { return None };
        let f = match self.reg().call(e) {
            Some(c) => c.site.f.clone(),
            None if super::kinds::mutant(self.it, "pureshadow") => self.it.modules[self.it.scope.module].funcs.get(name.as_str())?.clone(),
            None => return self.pure_refused(e, "the call site is not a registered module-function call (a local of that name, or not recorded)"),
        };
        if let Some(why) = self.pure_shape(&f, arguments) {
            return self.pure_refused(e, why);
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
                    Some(Bind::Handle(slot, c @ Class::Vec(_))) if self.vec_param(&p.type_) => {
                        // `nofast-widebind` (debug builds): guarded like any other
                        if self.wide(&p.type_, c) && !self.it.fast_off("widebind") {
                            Arg::Wide(*slot, c.clone())
                        } else {
                            Arg::Handle(*slot, c.clone())
                        }
                    }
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
                Arg::Wide(slot, c) => {
                    // the unit was compiled for a vector of literals: its guard would have left at every call
                    self.widebind |= matches!(
                        c,
                        Class::Vec(Elem::Scalar(Ty::Int(IntTy::Lit) | Ty::Flt(FloatTy::Lit)))
                    );
                    self.bind(n, Bind::Handle(slot, c));
                }
            }
        }
        let r = self.inline_body(&f);
        while self.scope_count() > base {
            self.pop_scope();
        }
        self.frames.pop();
        match r {
            Some(Out::Scalar(v)) => {
                self.pureinl = true;
                Some(v)
            }
            Some(Out::Struct(_)) => self.pure_refused(e, "a struct result"),
            None => self.pure_refused(e, "a callee statement or expression outside the subset"),
        }
    }

    /// Why `f` is not a pure helper machine code can inline from its declaration alone (`None`: it may be).
    fn pure_shape(&self, f: &Rc<FuncDef>, args: &[(Option<String>, E)]) -> Option<&'static str> {
        if f.ret.is_none() {
            return Some("no return value");
        }
        if !f.type_params.is_empty() || !f.decorators.is_empty() || f.is_async || f.is_extern || f.self_ty.is_some() {
            return Some("type parameters, decorators, async, extern or a method");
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

    /// Does a vector of class `c` bound to a parameter of type `t` need no guard? Only when the vector's elements are
    /// numbers of the parameter's own kind: integers (untyped literals or `int`) for an `int` or `i64` element type,
    /// floats (untyped literals or `f64`) for an `f64` one. Then the walker's retag rewrites at most a width tag beside
    /// the same bits, and the callee computes the same values from them. Every other pairing keeps the guard: integer
    /// literals bound to `Vec<f64>` become floats at the call (`[1, 2] / ...` divides floats), an empty vector has no
    /// element to say what it holds, and a nested vector or a tuple has elements the class does not describe
    /// (docs/design/interp-soundness/inline-step.md, "Untyped literals").
    fn wide(&self, t: &Type, c: &Class) -> bool {
        let Some(t) = self.vec_elem(t) else {
            return false;
        };
        // mutant `widekind`: the vector's class is not compared with the parameter's number kind
        if super::kinds::mutant(self.it, "widekind") {
            return IntTy::from_type(&t) == Some(IntTy::I64)
                || type_is_float(&t) == Some(FloatTy::F64);
        }
        let Class::Vec(Elem::Scalar(e)) = c else {
            return false;
        };
        match e {
            Ty::Int(IntTy::Lit | IntTy::I64) => IntTy::from_type(&t) == Some(IntTy::I64),
            Ty::Flt(FloatTy::Lit | FloatTy::F64) => type_is_float(&t) == Some(FloatTy::F64),
            _ => false,
        }
    }

    /// The element type of a vector or array parameter type, aliases resolved and references followed.
    fn vec_elem(&self, t: &Type) -> Option<Type> {
        match self.it.resolve_alias(t) {
            Type::Reference(t) | Type::MutableReference(t) => self.vec_elem(t),
            Type::Vec(t) | Type::Array(t, _) => Some(self.it.resolve_alias(t).clone()),
            Type::Parameterized(n, args) if n == "Vec" && args.len() == 1 => {
                Some(self.it.resolve_alias(&args[0]).clone())
            }
            _ => None,
        }
    }

    fn pure_refused(&mut self, e: E, why: &str) -> Option<Val> {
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
