//! Calls: free functions, closures, static paths, user and built-in methods, macros.

use super::{Lowerer, PResult};
use crate::codegen::portable::builtins;
use crate::codegen::portable::env::FnSig;
use crate::codegen::portable::ir::*;
use crate::codegen::portable::ty::{from_ast, Ty};
use crate::intrinsics::Intrinsic;
use crate::parser::{Expression, Type};
use crate::stdlib_surface::lowering::{ContextKind, Form};

type Args<'a> = [(Option<String>, &'a Expression<'a>)];

/// Structural unification used to infer generic arguments from actual argument types.
pub(super) fn unify(pat: &Ty, actual: &Ty, params: &[String], bound: &mut Vec<Ty>) {
    match (pat, actual) {
        (Ty::Param(n), a) if !matches!(a, Ty::Unknown) => {
            if let Some(i) = params.iter().position(|p| p == n) {
                if i < bound.len() && bound[i].is_unknown() {
                    bound[i] = a.clone();
                }
            }
        }
        (Ty::Vec(p), Ty::Vec(a)) | (Ty::Option(p), Ty::Option(a)) | (Ty::Set(p), Ty::Set(a)) | (Ty::Iter(p), Ty::Iter(a)) | (Ty::Range(p), Ty::Range(a)) => unify(p, a, params, bound),
        (Ty::Map(pk, pv), Ty::Map(ak, av)) | (Ty::Result(pk, pv), Ty::Result(ak, av)) => {
            unify(pk, ak, params, bound);
            unify(pv, av, params, bound);
        }
        (Ty::Tuple(p), Ty::Tuple(a)) => p.iter().zip(a).for_each(|(p, a)| unify(p, a, params, bound)),
        (Ty::Adt(pn, p), Ty::Adt(an, a)) if pn == an => p.iter().zip(a).for_each(|(p, a)| unify(p, a, params, bound)),
        (Ty::Fn(pp, pr), Ty::Fn(ap, ar)) => {
            pp.iter().zip(ap).for_each(|(p, a)| unify(p, a, params, bound));
            unify(pr, ar, params, bound);
        }
        _ => {}
    }
}

impl<'e> Lowerer<'e> {
    pub(super) fn call(&mut self, function: &Expression, args: &Args, want: Option<&Ty>) -> PResult<PExpr> {
        match function {
            Expression::Identifier { name, .. } => self.named_call(name, args, want),
            Expression::FieldAccess { object, field, .. } => {
                // The parser desugars `Type::ctor(..)` and (in `match`/`for` heads) `recv.method(..)` to
                // `Call(FieldAccess)`; a call of a field value would need parentheses in the source.
                if let Expression::Identifier { name: owner, .. } = object {
                    if self.lookup(owner).is_none() {
                        return self.path_call(owner, field, args, want);
                    }
                }
                self.method_call(object, field, None, args, want)
            }
            // `(|v| body)(x)` (what `x |> |v| body` desugars to): type the closure
            // parameters from the argument types, otherwise they default to the
            // wrong integer width on typed backends.
            Expression::Closure { .. } => {
                let mut lowered = Vec::new();
                for (_, a) in args.iter() {
                    lowered.push(self.expr(a, None)?);
                }
                let want_fn = Ty::Fn(lowered.iter().map(|v| v.ty.clone()).collect(), Box::new(Ty::Unknown));
                let f = self.expr(function, Some(&want_fn))?;
                let ret = match &f.ty {
                    Ty::Fn(_, r) => (**r).clone(),
                    _ => Ty::Unknown,
                };
                let out = lowered.into_iter().map(|v| self.own(v)).collect();
                Ok(PExpr::new(ret, PK::CallValue { f, args: out }))
            }
            other => {
                let f = self.expr(other, None)?;
                self.call_value(f, args)
            }
        }
    }

    fn named_call(&mut self, name: &str, args: &Args, want: Option<&Ty>) -> PResult<PExpr> {
        // `self::f()` is the module-relative path to the free function `f` (never a method call;
        // the parser keeps it distinct from `self.f()`). Portable modules are flat.
        if let Some(rest) = name.strip_prefix("self::") {
            return self.named_call(rest, args, want);
        }
        let plain: Vec<&Expression> = args.iter().map(|(_, e)| *e).collect();
        if let Some(intr) = Intrinsic::from_call_name(name).filter(|_| !self.shadows_intrinsic(name)) {
            return self.intrinsic(intr, &plain, false, want);
        }
        if matches!(name, "Some" | "Ok" | "Err") {
            return self.wrapper_ctor(name, &plain, want);
        }
        if let Some(l) = self.lookup(name) {
            if matches!(l.ty, Ty::Fn(..)) || l.ty.is_unknown() {
                let f = self.local_expr(name)?;
                return self.call_value(f, args);
            }
        }
        if let Some(last) = self.env.aliases.strip_modules(name) {
            return self.named_call(&last, args, want);
        }
        if let Some((owner, member)) = name.rsplit_once("::") {
            return self.path_call(owner, member, args, want);
        }
        if let Some(sig) = self.env.fns.get(name).cloned() {
            let (args, ret) = self.lower_args_sig(&sig, args, want, false)?;
            return Ok(PExpr::new(ret, PK::Call { name: name.to_string(), args }));
        }
        if let Some(en) = self.env.enum_of_variant(name).map(|s| s.to_string()) {
            return self.variant_ctor(&en, name, args, want);
        }
        if self.env.structs.get(name).is_some_and(|s| s.tuple) {
            return self.tuple_struct_ctor(name, args, want);
        }
        self.err(format!("call of unknown function `{name}`"))
    }

    /// `P(a, b)` for `struct P(A, B)`: a struct literal with fields `0`, `1`, ...
    fn tuple_struct_ctor(&mut self, name: &str, args: &Args, want: Option<&Ty>) -> PResult<PExpr> {
        let info = self.env.structs[name].clone();
        if args.len() != info.fields.len() {
            return self.err(format!("`{name}` takes {} field(s), got {}", info.fields.len(), args.len()));
        }
        let mut bound: Vec<Ty> = match want {
            Some(Ty::Adt(n, a)) if n == name => a.clone(),
            _ => vec![Ty::Unknown; info.type_params.len()],
        };
        let mut fields = Vec::new();
        for ((fname, fty), (_, a)) in info.fields.iter().zip(args.iter()) {
            let expect = fty.subst(&info.type_params, &bound);
            let v = self.expr(a, Some(&expect).filter(|t| !t.is_unknown()))?;
            unify(fty, &v.ty, &info.type_params, &mut bound);
            self.constrain(&expect, &v.ty);
            fields.push((fname.clone(), self.own(v)));
        }
        Ok(PExpr::new(Ty::Adt(name.to_string(), bound), PK::Struct { name: name.to_string(), fields }))
    }

    fn call_value(&mut self, f: PExpr, args: &Args) -> PResult<PExpr> {
        let (ptys, ret) = match &f.ty {
            Ty::Fn(p, r) => (p.clone(), (**r).clone()),
            _ => (vec![], Ty::Unknown),
        };
        let mut out = Vec::new();
        for (i, (_, a)) in args.iter().enumerate() {
            let v = self.expr(a, ptys.get(i))?;
            out.push(self.own(v));
        }
        Ok(PExpr::new(ret, PK::CallValue { f, args: out }))
    }

    /// Lower arguments against a signature, inferring generics; returns (args, return type).
    pub(super) fn lower_args_sig(
        &mut self,
        sig: &FnSig,
        args: &Args,
        want: Option<&Ty>,
        skip_self: bool,
    ) -> PResult<(Vec<PExpr>, Ty)> {
        let _ = skip_self;
        let mut bound = vec![Ty::Unknown; sig.type_params.len()];
        if let Some(w) = want {
            unify(&sig.ret, w, &sig.type_params, &mut bound);
        }
        let mut out = Vec::new();
        for (i, (_, a)) in args.iter().enumerate() {
            let Some((_, pty, mode)) = sig.params.get(i) else { return self.err("too many arguments") };
            let expect = pty.subst(&sig.type_params, &bound);
            let v = self.expr(a, Some(&expect).filter(|t| !t.is_unknown()))?;
            unify(pty, &v.ty, &sig.type_params, &mut bound);
            self.constrain(&expect, &v.ty);
            out.push(if *mode == ParamMode::Value { self.own(v) } else { v });
        }
        Ok((out, sig.ret.subst(&sig.type_params, &bound)))
    }

    fn path_call(&mut self, owner: &str, name: &str, args: &Args, want: Option<&Ty>) -> PResult<PExpr> {
        let owner = if owner == "Self" { self.owner.clone().unwrap_or_default() } else { owner.to_string() };
        if self.env.aliases.is_module(&owner) {
            return self.named_call(name, args, want);
        }
        let owner = self.env.aliases.strip_modules(&owner).unwrap_or(owner);
        let owner = self.env.aliases.nominal(&owner).unwrap_or(owner);
        // `Box<T>` is erased to `T` (`@transparent` in `std/rust_core.wji`), so its constructor `Box::new(x)` is `x`.
        if let ([(_, value)], true) = (
            args,
            self.env.aliases.std_type(&owner).is_some()
                && self.env.surface.is_identity(&owner, name),
        ) {
            let v = self.expr(value, want)?;
            return Ok(self.own(v));
        }
        let module = owner.rsplit("::").next().unwrap_or(&owner).to_string();
        if self.env.variant(&owner, name).is_none() && self.env.method(&owner, name).is_none() {
            if let Some(sig) = self.env.std_modules.lookup(&module, name) {
                return self.std_call(&module, name, sig, args);
            }
        }
        if self.env.variant(&owner, name).is_some() {
            return self.variant_ctor(&owner, name, args, want);
        }
        if self.env.method(&owner, name).is_none() && self.env.trait_impls.contains_key(&(owner.clone(), name.to_string())) {
            return self.generic_impl_call(&owner, name, args, want);
        }
        if let Some(sig) = self.env.method(&owner, name).cloned() {
            if sig.recv.is_some() {
                return self.ufcs_call(&owner, name, args, want);
            }
            let (a, ret) = self.lower_args_sig(&sig, args, want, false)?;
            return Ok(PExpr::new(ret, PK::StaticCall { owner, name: name.to_string(), args: a }));
        }
        let mut out = Vec::new();
        for (i, (_, a)) in args.iter().enumerate() {
            let w = self.env.surface.declared_static_arg(&owner, name, i).or_else(|| out.first().map(|p: &PExpr| p.ty.clone()).filter(|_| i > 0));
            let v = self.expr(a, w.as_ref())?;
            out.push(self.own(v));
        }
        match builtins::static_ret(&self.env.surface, &owner, name, &out, want) {
            Some(ty) => Ok(PExpr::new(ty, PK::StaticCall { owner, name: name.to_string(), args: out })),
            None => self.err(format!("unknown associated function `{owner}::{name}`")),
        }
    }

    /// `E::from(x)` with several `impl From<X> for E`: the impl is chosen by the argument type.
    fn generic_impl_call(&mut self, owner: &str, name: &str, args: &Args, want: Option<&Ty>) -> PResult<PExpr> {
        let single = self.env.trait_impls[&(owner.to_string(), name.to_string())].len() == 1;
        let first = match args.first() {
            Some((_, a)) if !single => Some(self.expr(a, None)?),
            _ => None,
        };
        let Some(mangled) = self.pick_impl(owner, name, first.as_ref().map(|e| e.ty.clone())) else {
            return self.err(format!("no `{owner}::{name}` impl for this argument type"));
        };
        let sig = self.env.method(owner, &mangled).cloned().expect("registered impl method");
        let (a, ret) = match first {
            None => self.lower_args_sig(&sig, args, want, false)?,
            Some(f) => {
                let (rest, ret) = self.lower_args_sig(&FnSig { params: sig.params[1..].to_vec(), ..sig.clone() }, &args[1..], want, false)?;
                let mut all = vec![if sig.params[0].2 == ParamMode::Value { self.own(f) } else { f }];
                all.extend(rest);
                (all, ret)
            }
        };
        Ok(PExpr::new(ret, PK::StaticCall { owner: owner.to_string(), name: mangled, args: a }))
    }

    /// The emitted name of the `owner::name` generic-trait impl whose first trait argument is
    /// `arg` (any impl when there is exactly one).
    pub(super) fn pick_impl(&mut self, owner: &str, name: &str, arg: Option<Ty>) -> Option<String> {
        let cands = self.env.trait_impls.get(&(owner.to_string(), name.to_string()))?.clone();
        if cands.len() == 1 {
            return Some(cands[0].1.clone());
        }
        let arg = self.resolve(&arg?);
        if let Some((_, n)) = cands.iter().find(|(targs, _)| targs.first() == Some(&arg)) {
            return Some(n.clone());
        }
        // An unsuffixed literal: the only integer (or float) impl, as rustc's inference picks it.
        let Ty::Var(v) = arg else { return None };
        let fits = |t: &Ty| if self.float_vars.contains(&v) { matches!(t, Ty::F32 | Ty::F64) } else if self.int_vars.contains(&v) { matches!(t, Ty::Int(_)) } else { false };
        let hits: Vec<&(Vec<Ty>, String)> = cands.iter().filter(|(targs, _)| targs.first().is_some_and(fits)).collect();
        let [(targs, n)] = hits.as_slice() else { return None };
        let (t, n) = (targs[0].clone(), n.clone());
        self.constrain(&t, &arg);
        Some(n)
    }

    fn std_call(&mut self, module: &str, name: &str, sig: crate::codegen::portable::std_modules::StdSig, args: &Args) -> PResult<PExpr> {
        if args.len() != sig.params.len() {
            return self.err(format!("`{module}::{name}` takes {} argument(s)", sig.params.len()));
        }
        let mut out = Vec::new();
        for ((_, a), want) in args.iter().zip(&sig.params) {
            out.push(self.expr(a, Some(want))?);
        }
        Ok(PExpr::new(sig.ret, PK::StdCall { module: module.to_string(), name: name.to_string(), args: out }))
    }

    /// `Type::method(recv, args...)` form of a method call.
    fn ufcs_call(&mut self, owner: &str, name: &str, args: &Args, want: Option<&Ty>) -> PResult<PExpr> {
        let Some(((_, recv), rest)) = args.split_first() else { return self.err("method call without receiver") };
        let _ = owner;
        self.method_call(recv, name, None, rest, want)
    }

    pub(super) fn variant_ctor(&mut self, en: &str, var: &str, args: &Args, want: Option<&Ty>) -> PResult<PExpr> {
        let info = self.env.variant(en, var).cloned().unwrap();
        let einfo = self.env.enums.get(en).cloned().unwrap();
        let mut bound = self.enum_args_from_want(en, want);
        let mut fields = Vec::new();
        for (i, (_, a)) in args.iter().enumerate() {
            let Some((fname, fty)) = info.fields.get(i) else { return self.err(format!("too many fields for `{en}::{var}`")) };
            let expect = fty.subst(&einfo.type_params, &bound);
            let v = self.expr(a, Some(&expect).filter(|t| !t.is_unknown()))?;
            unify(fty, &v.ty, &einfo.type_params, &mut bound);
            self.constrain(&expect, &v.ty);
            fields.push((fname.clone(), self.own(v)));
        }
        Ok(PExpr::new(Ty::Adt(en.to_string(), bound), PK::Variant { enum_name: en.to_string(), variant: var.to_string(), fields }))
    }

    fn wrapper_ctor(&mut self, name: &str, args: &[&Expression], want: Option<&Ty>) -> PResult<PExpr> {
        let Some(arg) = args.first() else { return self.err(format!("`{name}` without argument")) };
        match name {
            "Some" => {
                let w = match want {
                    Some(Ty::Option(t)) => Some((**t).clone()),
                    _ => None,
                };
                let v = self.expr(arg, w.as_ref())?;
                let v = self.own(v);
                Ok(PExpr::new(Ty::Option(Box::new(v.ty.clone())), PK::Some(v)))
            }
            "Ok" => {
                let (w, e) = match want {
                    Some(Ty::Result(t, e)) => (Some((**t).clone()), (**e).clone()),
                    _ => (None, Ty::Unknown),
                };
                let v = self.expr(arg, w.as_ref())?;
                let v = self.own(v);
                Ok(PExpr::new(Ty::Result(Box::new(v.ty.clone()), Box::new(e)), PK::Ok(v)))
            }
            _ => {
                let (t, w) = match want {
                    Some(Ty::Result(t, e)) => ((**t).clone(), Some((**e).clone())),
                    _ => (Ty::Unknown, None),
                };
                let v = self.expr(arg, w.as_ref())?;
                let v = self.own(v);
                Ok(PExpr::new(Ty::Result(Box::new(t), Box::new(v.ty.clone())), PK::Err(v)))
            }
        }
    }

    pub(super) fn method_call(
        &mut self,
        object: &Expression,
        method: &str,
        turbofish: Option<&[Type]>,
        args: &Args,
        want: Option<&Ty>,
    ) -> PResult<PExpr> {
        self.method_result(object, method, turbofish, args, want)
            .map(super::lent::value_of)
    }

    /// A method call; one of a method declared `-> &mut T` is a borrow of the place it names (`PK::BorrowMut`), which `let` binds
    /// as an alias and every other use reads or writes ([`Self::method_call`]).
    pub(super) fn method_result(
        &mut self,
        object: &Expression,
        method: &str,
        turbofish: Option<&[Type]>,
        args: &Args,
        want: Option<&Ty>,
    ) -> PResult<PExpr> {
        // Quirk of the `match`-head parser: `recv.name::<T>(..)` arrives as `MethodCall { method: "", object: FieldAccess }`.
        if method.is_empty() {
            if let Expression::FieldAccess {
                object: inner,
                field,
                ..
            } = object
            {
                return self.method_result(inner, field, turbofish, args, want);
            }
        }
        let recv = self.expr(object, None)?;
        let rty = self.resolve_for_dispatch(&recv.ty);
        let recv = PExpr { ty: rty, ..recv };
        if method == crate::parser::optional_chain::OPT_CHAIN {
            return self.optional_chain(recv, args);
        }
        let owner_ty = match &recv.ty {
            Ty::Adt(n, a) => Some((n.clone(), a.clone())),
            _ => None,
        };
        let builtin_ordering = crate::codegen::portable::ordering::is_ordering(&recv.ty) && !self.env.enums.contains_key(crate::codegen::portable::ordering::NAME);
        if let Some((owner, targs)) = owner_ty.filter(|_| !builtin_ordering) {
            if let Some(sig) = self.env.method(&owner, method).cloned() {
                return self.user_method(recv, &owner, &targs, method, &sig, args, want);
            }
            // a method of a generic trait's impl (`impl Into<Label> for Meters`), registered under the impl's own name
            if let Some(emitted) = self.pick_impl(&owner, method, want.cloned()) {
                if let Some(sig) = self
                    .env
                    .method(&owner, &emitted)
                    .filter(|s| s.recv.is_some())
                    .cloned()
                {
                    return self.user_method(recv, &owner, &targs, &emitted, &sig, args, want);
                }
            }
            return match self.std_form(&recv, method, args, want)? {
                Some(value) => Ok(value),
                None => self.err(format!("no method `{method}` on `{owner}`")),
            };
        }
        if let Ty::Param(p) = &recv.ty {
            let traits = self.bounds.get(p).cloned().unwrap_or_default();
            for t in traits {
                if let Some(sig) = self.env.method(&t, method).cloned() {
                    return self.user_method(recv, &t, &[], method, &sig, args, want);
                }
            }
            // `t.into()` for `T: Into<string>`: the std types that convert into a string are
            // the string types themselves (and `char`, a one-character string on JS), so it is
            // a checked conversion of the generic value to `string`.
            let converted = self.bounds.get(p).into_iter().flatten().find_map(|b| {
                self.env
                    .surface
                    .bound_conversion(&super::expr::type_from_str(b)?, method)
            });
            if converted == Some(Ty::Str) && args.is_empty() {
                return Ok(PExpr::new(Ty::Str, PK::Cast(self.own(recv), Ty::Str)));
            }
        }
        self.builtin_method(recv, method, turbofish, args, want)
    }

    #[allow(clippy::too_many_arguments)]
    fn user_method(&mut self, recv: PExpr, owner: &str, targs: &[Ty], method: &str, sig: &FnSig, args: &Args, want: Option<&Ty>) -> PResult<PExpr> {
        let mut sig = sig.clone();
        let tp = self.env.structs.get(owner).map(|s| s.type_params.clone()).or_else(|| self.env.enums.get(owner).map(|e| e.type_params.clone())).unwrap_or_default();
        if !targs.is_empty() {
            sig.params = sig
                .params
                .iter()
                .map(|(n, t, m)| (n.clone(), t.subst(&tp, targs), *m))
                .collect();
            sig.ret = sig.ret.subst(&tp, targs);
        }
        if sig.lends {
            return self.lent_call(recv, owner, method, &sig, (&tp, targs), args);
        }
        let recv = if sig.recv == Some(ParamMode::Value) {
            self.own(recv)
        } else {
            recv
        };
        let (a, ret) = self.lower_args_sig(&sig, args, want, true)?;
        Ok(PExpr::new(
            ret,
            PK::Method {
                recv,
                name: method.to_string(),
                args: a,
                res: Resolution::User {
                    owner: owner.to_string(),
                },
            },
        ))
    }

    /// A call that the declaration it finds says is a form of the language, not a call (`@lowers` in `std/rust_core.wji`): a copy,
    /// a range index, a conversion. `None` for any other call.
    fn std_form(
        &mut self,
        recv: &PExpr,
        method: &str,
        args: &Args,
        want: Option<&Ty>,
    ) -> PResult<Option<PExpr>> {
        let Some(form) = self.env.surface.form(&recv.ty, method) else {
            return Ok(None);
        };
        let ty = recv.ty.clone();
        Ok(match (form, args) {
            // an iterator is a position in a sequence, not a value to copy
            (Form::Copy, []) if !matches!(ty, Ty::Iter(_)) => {
                Some(PExpr::new(ty, PK::Copy(recv.clone())))
            }
            // `v[a..b]` / `s[a..]` (the parser's `.slice(a, b)`): byte offsets on strings
            (Form::RangeIndex, [(_, start), (_, end)]) => {
                let (a, b) = (
                    self.expr(start, Some(&Ty::usize()))?,
                    self.expr(end, Some(&Ty::usize()))?,
                );
                let (a, b) = (self.ensure_usize(a), self.ensure_usize(b));
                let range = PExpr::new(
                    Ty::Range(Box::new(Ty::usize())),
                    PK::Range {
                        start: a,
                        end: b,
                        inclusive: false,
                    },
                );
                Some(PExpr::new(ty, PK::Index(recv.clone(), range)))
            }
            // `x.into()` where the expected type has `impl From<X>`: that impl's `from`
            (Form::Conversion, []) => {
                let Some(Ty::Adt(target, _)) = want.map(|w| self.resolve(w)) else {
                    return Ok(None);
                };
                let Some(from) = self.pick_impl(&target, "from", Some(ty)) else {
                    return Ok(None);
                };
                let value = self.own(recv.clone());
                Some(PExpr::new(
                    want.cloned().unwrap_or(Ty::Unknown),
                    PK::StaticCall {
                        owner: target,
                        name: from,
                        args: vec![value],
                    },
                ))
            }
            _ => None,
        })
    }

    fn builtin_method(
        &mut self,
        recv: PExpr,
        method: &str,
        turbofish: Option<&[Type]>,
        args: &Args,
        want: Option<&Ty>,
    ) -> PResult<PExpr> {
        if recv.ty.is_unknown() {
            return self.err(format!("cannot infer receiver type for `.{method}()` (annotate the variable or closure parameter)"));
        }
        if let Some(value) = self.std_form(&recv, method, args, want)? {
            return Ok(value);
        }
        let tf = turbofish
            .and_then(|t| t.first())
            .map(|t| from_ast(t, &self.generics, &self.env.aliases));
        let given = tf.and_then(|t| self.env.surface.turbofish_ret(&recv.ty, method, &t));
        let want_for_ret: Option<Ty> = given.or_else(|| want.cloned());
        let mut lowered: Vec<PExpr> = Vec::new();
        for (i, (_, a)) in args.iter().enumerate() {
            let w = builtins::arg_want(&self.env.surface, &recv.ty, method, i, &lowered);
            let v = self.expr(a, w.as_ref())?;
            if let Some(w) = &w {
                self.constrain(w, &v.ty);
            }
            lowered.push(
                if builtins::stores_arg(&self.env.surface, &recv.ty, method, i) {
                    self.own(v)
                } else {
                    v
                },
            );
        }
        let ty = builtins::ret_ty(
            &self.env.surface,
            &recv.ty,
            method,
            &lowered,
            want_for_ret.as_ref(),
        );
        let Some(mut ty) = ty else {
            return self.err(format!(
                "built-in method `{}::{method}` is not supported",
                recv.ty.describe()
            ));
        };
        let row = self.env.surface.row(&recv.ty, method);
        // gathered into a collection (`collect`): its elements are the receiver's
        if row.is_some_and(|r| r.from_context == Some(ContextKind::Collection)) {
            if ty == Ty::Vec(Box::new(Ty::Unknown)) {
                ty = Ty::Vec(Box::new(recv.ty.elem().unwrap_or(Ty::Unknown)));
            }
            if let (Some(src), Some(dst)) = (recv.ty.elem(), ty.elem()) {
                self.constrain(&dst, &src);
            }
        }
        // SPEC-NUM-014: a length (declared `-> usize`) is usable as `int` (`i < v.len()` with `i: int`, `-> int { v.len() }`).
        let ty = if row.is_some_and(|r| r.returns_usize) {
            self.len_var()
        } else {
            ty
        };
        Ok(PExpr::new(
            ty,
            PK::Method {
                recv,
                name: method.to_string(),
                args: lowered,
                res: Resolution::Builtin,
            },
        ))
    }

    /// Deprecated `name!(..)` macro nodes the parser left in the AST (`format!`, `vec![..]`, and
    /// intrinsic macros with non-literal arguments).
    pub(super) fn macro_call(&mut self, name: &str, args: &[&Expression], is_repeat: bool, want: Option<&Ty>) -> PResult<PExpr> {
        match Intrinsic::from_macro_name(name) {
            Some(intr) => self.intrinsic(intr, args, is_repeat, want),
            None => self.err(format!("macro `{name}!`")),
        }
    }
}
