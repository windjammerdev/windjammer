//! `Default::default()` support.

use super::engine::Interpreter;
use super::error::{semantic, R};
use super::int::IntTy;
use super::type_keys::{display_type_name, TypeDecl};
use super::value::*;
use crate::parser::Type;
use crate::stdlib_surface::lowering::CoreType;
use std::rc::Rc;

impl Interpreter {
    /// The default value of `t`, a type written in the running module.
    pub(crate) fn default_for(&mut self, t: &Type) -> R {
        self.default_in(self.scope.module, t)
    }

    /// The default value of the type a type parameter is bound to: a type read off a value has the declaration's key
    /// for a name, whatever module the running function is in.
    pub(crate) fn default_for_bound(&mut self, t: &Type) -> R {
        match t {
            Type::Custom(key) if self.own_type_module(key).is_some() => self.default_of_own(key),
            _ => self.default_for(t),
        }
    }

    /// The default value of `t`, a type written in `module`.
    fn default_in(&mut self, module: usize, t: &Type) -> R {
        if let Some(it) = IntTy::from_type(t) {
            return Ok(Value::Int(0, it));
        }
        if let Some(ft) = type_is_float(t) {
            return Ok(Value::Float(0.0, ft));
        }
        match t {
            Type::Bool => Ok(Value::Bool(false)),
            Type::String => Ok(Value::str("")),
            Type::Vec(_) => Ok(Value::vec(vec![])),
            Type::Array(item, len) => {
                let items: R<Vec<Value>> =
                    (0..*len).map(|_| self.default_in(module, item)).collect();
                Ok(Value::vec(items?))
            }
            Type::Option(_) => Ok(Value::none()),
            Type::Tuple(ts) => {
                let mut out = Vec::new();
                for x in ts {
                    out.push(self.default_in(module, x)?);
                }
                Ok(Value::tuple(out))
            }
            Type::Reference(i) | Type::MutableReference(i) => self.default_in(module, i),
            Type::Parameterized(n, _) | Type::Custom(n) => {
                match n.as_str() {
                    "str" | "string" => return Ok(Value::str("")),
                    "char" => return Ok(Value::Char('\0')),
                    _ => {}
                }
                match self.type_decl(module, n) {
                    TypeDecl::Own(key) => self.default_of_own(&key),
                    TypeDecl::Core(name) => self
                        .default_of_core(&name)
                        .unwrap_or_else(|| Err(no_default(n))),
                    TypeDecl::Other => match self.type_aliases.get(n).cloned() {
                        Some(target) => self.default_in(module, &target),
                        // `impl Default for` a type of a crate, or no default at all
                        None => self.default_of_own(&self.trait_key(module, n)),
                    },
                }
            }
            other => Err(semantic(format!("no default value for type {:?}", other))),
        }
    }

    /// The default value of the program's struct or enum `key`: its own `default()`, else a struct's field by field.
    fn default_of_own(&mut self, key: &str) -> R {
        if let Some(f) = self
            .methods
            .get(&(key.to_string(), "default".to_string()))
            .cloned()
        {
            return self.call_func(&f, vec![], None);
        }
        let Some(def) = self.structs.get(key) else {
            return Err(no_default(key));
        };
        // a field's type is a name of the module that declares the struct
        let (home, copy, fields) = (def.module, def.copy, def.fields.clone());
        let mut out = Vec::new();
        for (name, t) in fields.iter() {
            out.push((Rc::from(*name), self.default_in(home, t)?));
        }
        Ok(self.make_struct(key, out, copy))
    }

    /// The default value of a type that `std/rust_core.wji` declares, by the name of its declaration: what its declared
    /// `new()` without arguments gives, and no value for an `Option`. `None` for a type with neither.
    pub(crate) fn default_of_core(&mut self, name: &str) -> Option<R> {
        if CoreType::from_trait(name) == Some(CoreType::Option) {
            return Some(Ok(Value::none()));
        }
        let (_, _, params, _) =
            crate::ir::stdlib_tables::shared_core_surface().declared_static(name, "new")?;
        let new = self
            .builtins
            .function(&format!("{name}::new"))
            .filter(|_| params.is_empty())?;
        Some(new(self, vec![]))
    }

    /// The `Default` of a value's own type (for `mem::take`).
    pub(crate) fn default_like(&mut self, v: &Value) -> R {
        Ok(match v {
            Value::Int(_, t) => Value::Int(0, *t),
            Value::Float(_, t) => Value::Float(0.0, *t),
            Value::Bool(_) => Value::Bool(false),
            Value::Str(_) => Value::str(""),
            Value::Vec(_) => Value::vec(vec![]),
            Value::Map(m) => Value::Map(Rc::new(m.empty_like())),
            Value::Set(m) => Value::Set(Rc::new(m.empty_like())),
            Value::Char(_) => Value::Char('\0'),
            Value::Enum(e) => match &e.ty {
                Name::Core(std) => self
                    .default_of_core(std.trait_name())
                    .unwrap_or_else(|| Err(no_default(std.trait_name())))?,
                Name::Static(std) => return Err(no_default(std)),
                Name::Shared(key) => self.default_of_own(key)?,
            },
            Value::Struct(s) => self.default_of_own(&s.name)?,
            Value::Unit => Value::Unit,
            other => return Err(semantic(format!("no default for {}", other.type_name()))),
        })
    }
}

fn no_default(written: &str) -> super::error::Ctl {
    semantic(format!(
        "no default value for type `{}`",
        display_type_name(written)
    ))
}
