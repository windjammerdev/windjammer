//! `impl From<S> for T`: several impls of one target coexist and are chosen by the argument's type,
//! for `T::from(x)`, `x.into()` and the conversion `?` applies to an error.

use super::builtins::Kind;
use super::engine::{FuncDef, Interpreter};
use super::int::IntTy;
use super::place::deref_value;
use super::type_keys::{display_type_name, TypeDecl};
use super::value::*;
use crate::parser::Type;
use std::rc::Rc;

/// How well a value fits a declared type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Fit {
    /// The value is of another type.
    No,
    /// A tree map where a hash map is declared, or the reverse: some std functions build one for the other.
    Unlikely,
    /// It may be of this type: an unsuffixed literal, the payload of an empty container, a shape that is not modeled.
    Maybe,
    /// An unsuffixed integer literal and `int`, the type it has by itself.
    Likely,
    Yes,
}

fn yes_if(is: bool) -> Fit {
    if is {
        Fit::Yes
    } else {
        Fit::No
    }
}

/// What an enum value holds (`Some(x)`, `Err(e)`).
fn payload_of(e: &EnumVal) -> Option<&Value> {
    match &e.payload {
        Payload::Tuple(parts) => parts.first(),
        _ => None,
    }
}

impl Interpreter {
    /// How well `v` fits `t`, a type written in `module`. A container fits when what it holds does: all elements have
    /// one type, so the first one tells.
    fn fit(&mut self, module: usize, v: &Value, t: &Type) -> Fit {
        match t {
            Type::Reference(i) | Type::MutableReference(i) => return self.fit(module, v, i),
            Type::Infer | Type::Generic(_) => return Fit::Maybe,
            _ => {}
        }
        if let Some(ty) = IntTy::from_type(t) {
            return match v {
                Value::Int(_, IntTy::Lit) if ty == IntTy::I64 && matches!(t, Type::Int) => {
                    Fit::Likely
                }
                Value::Int(_, IntTy::Lit) => Fit::Maybe,
                Value::Int(_, w) => yes_if(*w == ty),
                _ => Fit::No,
            };
        }
        if let Some(ty) = type_is_float(t) {
            return match v {
                Value::Float(_, FloatTy::Lit) => Fit::Maybe,
                Value::Float(_, w) => yes_if(*w == ty),
                _ => Fit::No,
            };
        }
        match t {
            Type::Bool => yes_if(matches!(v, Value::Bool(_))),
            Type::String => yes_if(matches!(v, Value::Str(_))),
            Type::Vec(item) => match v {
                Value::Vec(items) => self.fit_part(module, items.first(), item),
                _ => Fit::No,
            },
            Type::Array(item, len) => match v {
                Value::Vec(items) if items.len() == *len => {
                    self.fit_part(module, items.first(), item)
                }
                _ => Fit::No,
            },
            Type::Tuple(ts) => match v {
                Value::Tuple(items) if items.len() == ts.len() => ts
                    .iter()
                    .zip(items.iter())
                    .map(|(t, v)| self.fit(module, v, t))
                    .min()
                    .unwrap_or(Fit::Yes),
                Value::Unit => yes_if(ts.is_empty()),
                _ => Fit::No,
            },
            Type::Option(some) => match (Kind::of(v), v) {
                (Kind::Option, Value::Enum(e)) => self.fit_part(module, payload_of(e), some),
                _ => Fit::No,
            },
            Type::Result(ok, err) => match (Kind::of(v), v) {
                (Kind::Result, Value::Enum(e)) => {
                    self.fit_part(module, payload_of(e), if e.idx == 0 { ok } else { err })
                }
                _ => Fit::No,
            },
            Type::Custom(name) => self.fit_named(module, v, name, &[]),
            Type::Parameterized(name, args) => self.fit_named(module, v, name, args),
            _ => match v {
                Value::Bool(_)
                | Value::Char(_)
                | Value::Int(..)
                | Value::Float(..)
                | Value::Str(_) => Fit::No,
                _ => Fit::Maybe,
            },
        }
    }

    /// What a container holds against its declared type: nothing held says nothing.
    fn fit_part(&mut self, module: usize, part: Option<&Value>, t: &Type) -> Fit {
        part.map_or(Fit::Maybe, |v| self.fit(module, v, t))
    }

    /// `v` against a type written as a name, by the declaration the name means in `module`.
    fn fit_named(&mut self, module: usize, v: &Value, name: &str, args: &[Type]) -> Fit {
        match name {
            "bool" => return yes_if(matches!(v, Value::Bool(_))),
            "char" => return yes_if(matches!(v, Value::Char(_))),
            "str" | "string" => return yes_if(matches!(v, Value::Str(_))),
            _ => {}
        }
        match v {
            // no name lookup for the two frequent answers of an operator: `v * v` and `v * 2.0`
            Value::Struct(s)
                if *s.name == *name && args.is_empty() && self.dup_types.is_empty() =>
            {
                return Fit::Yes
            }
            Value::Bool(_) | Value::Char(_) | Value::Int(..) | Value::Float(..)
                if !self.type_aliases.contains_key(name) =>
            {
                return Fit::No
            }
            _ => {}
        }
        match self.type_decl(module, name) {
            TypeDecl::Own(key) => match v {
                Value::Struct(s) => yes_if(*s.name == *key),
                Value::Enum(e) => yes_if(matches!(&e.ty, Name::Shared(own) if **own == *key)),
                _ => Fit::No,
            },
            TypeDecl::Core(std) => match (v, self.default_of_core(&std)) {
                (Value::Str(_), Some(Ok(Value::Str(_)))) => Fit::Yes,
                (Value::Vec(items), Some(Ok(Value::Vec(_)))) => {
                    self.fit_args(module, &[items.first()], args)
                }
                (Value::Set(m), Some(Ok(Value::Set(empty)))) => {
                    let item = m.keys().next().map(|k| k.0.clone());
                    let fit = self.fit_args(module, &[item.as_ref()], args);
                    if m.hashed == empty.hashed {
                        fit
                    } else {
                        fit.min(Fit::Unlikely)
                    }
                }
                (Value::Map(m), Some(Ok(Value::Map(empty)))) => {
                    let entry = m.iter().next().map(|(k, x)| (k.0.clone(), x.into_owned()));
                    let (key, item) = (entry.as_ref().map(|e| &e.0), entry.as_ref().map(|e| &e.1));
                    let fit = self.fit_args(module, &[key, item], args);
                    if m.hashed == empty.hashed {
                        fit
                    } else {
                        fit.min(Fit::Unlikely)
                    }
                }
                (Value::Enum(e), _) if e.core().is_some_and(|ty| ty.trait_name() == std) => {
                    // `Option<T>` holds a `T`, `Result<T, E>` one of the two
                    let held = if args.len() > 1 {
                        args.get(e.idx as usize)
                    } else {
                        args.first()
                    };
                    held.map_or(Fit::Yes, |t| self.fit_part(module, payload_of(e), t))
                }
                (_, Some(_)) | (Value::Enum(_), None) => Fit::No,
                (_, None) => self.fit_other(v, &std),
            },
            TypeDecl::Other => match self.type_aliases.get(name).cloned() {
                Some(target) => self.fit(module, v, &target),
                None => self.fit_other(v, name),
            },
        }
    }

    /// The parts of a container against its written type arguments; a type written without them says nothing about them.
    fn fit_args(&mut self, module: usize, parts: &[Option<&Value>], args: &[Type]) -> Fit {
        if args.len() != parts.len() {
            return Fit::Maybe;
        }
        parts
            .iter()
            .zip(args)
            .map(|(v, t)| self.fit_part(module, *v, t))
            .min()
            .unwrap_or(Fit::Maybe)
    }

    /// `v` against a type the program does not declare and whose shape is not known here (`Rc<T>`, a crate's type).
    fn fit_other(&self, v: &Value, name: &str) -> Fit {
        if v.type_name() == display_type_name(name) {
            Fit::Yes
        } else {
            Fit::Maybe
        }
    }

    /// The impl whose declared source type fits `v` best; the first of several that fit equally well.
    fn best_fit(&mut self, impls: &[(Type, Rc<FuncDef>)], v: &Value) -> Option<Rc<FuncDef>> {
        let mut best = (Fit::No, None);
        for (declared, f) in impls {
            let fit = self.fit(f.module, v, declared);
            if fit > best.0 {
                best = (fit, Some(f));
            }
        }
        best.1.cloned()
    }

    /// The `From<S>` impl of `target` whose `S` fits `arg` best (`None` when `target` has no `From` impls).
    pub(crate) fn from_impl_for(&mut self, target: &str, arg: &Value) -> Option<Rc<FuncDef>> {
        if let [(_, only)] = self.from_impls.get(target)?.as_slice() {
            return Some(only.clone());
        }
        let arg = deref_value(arg.clone()).ok()?;
        let impls = self.from_impls.get(target)?.clone();
        self.best_fit(&impls, &arg)
    }

    /// The operator impl of `ty` (`impl Mul<f32> for V`, `impl Mul<V> for V`) whose declared right-hand type fits
    /// `rhs` best; `None` when the type has fewer than two impls of that operator (the plain method applies).
    pub(crate) fn op_impl_for(
        &mut self,
        ty: &str,
        method: &str,
        rhs: &Value,
    ) -> Option<Rc<FuncDef>> {
        let impls = self
            .op_impls
            .get(&(ty.to_string(), method.to_string()))
            .filter(|impls| impls.len() > 1)?
            .clone();
        self.best_fit(&impls, rhs)
    }

    /// `f` is one `from` of a type with several `From` impls: the impl chosen by `arg`'s type, if different.
    pub(crate) fn pick_from(&mut self, f: &Rc<FuncDef>, arg: &Value) -> Option<Rc<FuncDef>> {
        let ty = f.self_ty.as_ref()?;
        if self.from_impls.get(&**ty).is_none_or(|v| v.len() < 2) {
            return None;
        }
        self.from_impl_for(ty, arg).filter(|p| !Rc::ptr_eq(p, f))
    }

    /// `v.into()`: the declared type's `From` impl chosen by `v`, else the plain coercion to that type.
    pub(crate) fn convert_into(&mut self, v: &Value) -> super::error::R {
        match self.type_hint.take() {
            Some(Type::Custom(target))
                if v.type_name() != target && self.from_impl_for(&target, v).is_some() =>
            {
                let f = self.from_impl_for(&target, v).expect("checked");
                self.call_func(&f, vec![v.clone()], None)
            }
            Some(t) => self.coerce(v.clone(), &t),
            None => Ok(v.clone()),
        }
    }
}
