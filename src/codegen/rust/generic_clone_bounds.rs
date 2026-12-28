//! Which type parameters of a generic `impl` a method copies out of a value it only borrows.
//!
//! A method that reads `self.items[i]` as a value while its receiver is `&self` gets `.clone()` on the element, so the Rust
//! method needs `T: Clone`. The types decide it: the declared type of the place that is read and how the reading position
//! takes it (by value or by reference). No field name does, and a place whose type is not known adds no bound.

use std::collections::{BTreeSet, HashMap};

use crate::parser::{Expression, FunctionDecl, MatchArm, Pattern, Statement, Type, UnaryOp};
use crate::type_classification::is_language_level_explicit_clone;

use super::stdlib_signature_specialization::substitute_type;
use super::CodeGenerator;
use crate::ir::stdlib_tables::{is_element_container, is_map_container};

impl<'ast> CodeGenerator<'ast> {
    /// The `T: Clone` bounds `func` needs beside those its `impl` declares, for the type parameters it copies out of a
    /// borrowed receiver or parameter. A trait's method takes none of its own (Rust refuses a stricter `impl` method):
    /// the `impl` states them, see [`Self::clone_bounds_of_trait_impl`].
    pub(super) fn infer_clone_where_bounds(
        &mut self,
        func: &FunctionDecl<'ast>,
    ) -> Vec<(String, Vec<String>)> {
        if self.current_impl_generic_type_params.is_empty() {
            return Vec::new();
        }
        let cloned = self.type_params_copied_from_borrows(func);
        self.idiom
            .impl_methods_cloning_params
            .insert(func.name.clone(), cloned.clone());
        if self.in_trait_impl {
            return Vec::new();
        }
        let declared = |p: &String| {
            let mut bounds = self
                .current_impl_declared_bounds
                .iter()
                .filter(|(n, _)| n == p)
                .flat_map(|(_, b)| b);
            bounds.any(|b| crate::type_classification::is_clone_bound(b))
        };
        cloned
            .into_iter()
            .filter(|p| !declared(p))
            .map(|p| (p, vec!["Clone".to_string()]))
            .collect()
    }

    /// The type parameters the methods of the trait `impl` just emitted copy out of borrowed values.
    pub(super) fn clone_bounds_of_trait_impl(&self) -> BTreeSet<String> {
        self.idiom
            .impl_methods_cloning_params
            .values()
            .flatten()
            .cloned()
            .collect()
    }

    fn type_params_copied_from_borrows(&self, func: &FunctionDecl<'ast>) -> BTreeSet<String> {
        let mut walk = CopiedReads {
            gen: self,
            places: HashMap::new(),
            copied: BTreeSet::new(),
        };
        for p in &func.parameters {
            let held = match &p.type_ {
                _ if p.name == "self" => self.impl_target_type(),
                Type::Reference(t) | Type::MutableReference(t) => Some(t.as_ref().clone()),
                t => Some(t.clone()),
            };
            if let Some(ty) = held {
                walk.places.insert(
                    p.name.clone(),
                    Place {
                        ty,
                        borrowed: self.emitted_rust_ref_formals.contains(&p.name),
                    },
                );
            }
        }
        walk.block(&func.body, func.return_type.is_some());
        walk.copied
    }

    /// The type the current `impl` is for, with its own parameters as the arguments (`impl Bag<T>` -> `Bag<T>`).
    fn impl_target_type(&self) -> Option<Type> {
        let written = self.current_struct_name.as_deref()?;
        Some(super::types::parse_wj_type_name(written)).map(|t| match t {
            Type::Custom(name) => {
                let args = self
                    .current_impl_generic_type_params
                    .iter()
                    .cloned()
                    .map(Type::Custom)
                    .collect();
                Type::Parameterized(name, args)
            }
            other => other,
        })
    }
}

/// How a position takes the value of the expression in it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Use {
    Value,
    Read,
}

/// A place with a declared type: the type of the value in it, and whether it is reached through a reference.
#[derive(Clone)]
struct Place {
    ty: Type,
    borrowed: bool,
}

struct CopiedReads<'g, 'ast> {
    gen: &'g CodeGenerator<'ast>,
    /// The parameters and bindings whose type is known here.
    places: HashMap<String, Place>,
    copied: BTreeSet<String>,
}

impl<'ast> CopiedReads<'_, 'ast> {
    /// The place an expression names (`self.items[i]`), `None` when it names none or its type is not known.
    fn place(&self, expr: &Expression<'ast>) -> Option<Place> {
        match expr {
            Expression::Identifier { name, .. } => self.places.get(name).cloned(),
            Expression::FieldAccess { object, field, .. } => {
                let of = self.place(object)?;
                Some(Place {
                    ty: self.field_type(&of.ty, field)?,
                    borrowed: of.borrowed,
                })
            }
            Expression::Index { object, index, .. } => {
                let of = self.place(object)?;
                let ty = match (&of.ty, *index) {
                    (_, Expression::Range { .. }) => of.ty,
                    (Type::Array(elem, _), _) => elem.as_ref().clone(),
                    (Type::Parameterized(name, args), _) if is_map_container(name) => {
                        args.get(1)?.clone()
                    }
                    (list, _) => list.vec_element_type()?.clone(),
                };
                Some(Place {
                    ty,
                    borrowed: of.borrowed,
                })
            }
            _ => None,
        }
    }

    /// The type of a value that is copied when `expr` is read as one: only a place behind a reference is.
    fn borrowed_place(&self, expr: &Expression<'ast>) -> Option<Type> {
        self.place(expr).filter(|p| p.borrowed).map(|p| p.ty)
    }

    fn field_type(&self, owner: &Type, field: &str) -> Option<Type> {
        let (name, args): (&str, &[Type]) = match owner {
            Type::Tuple(slots) => return slots.get(field.parse::<usize>().ok()?).cloned(),
            Type::Custom(name) => (name, &[]),
            Type::Parameterized(name, args) => (name, args),
            _ => return None,
        };
        let declared = self.gen.lookup_struct_field_types(name)?.get(field)?;
        if args.is_empty() {
            return Some(declared.clone());
        }
        let params = self
            .gen
            .idiom
            .generic_type_params
            .get(name)
            .filter(|p| p.len() == args.len())?;
        let subst: Vec<(String, Type)> = params.iter().cloned().zip(args.iter().cloned()).collect();
        Some(substitute_type(declared, &subst))
    }

    /// A value of type `ty` is copied out of a borrow: every type parameter it holds has to be `Clone`.
    fn copy(&mut self, ty: &Type) {
        match ty {
            Type::Custom(name) | Type::Generic(name)
                if self.gen.current_impl_generic_type_params.contains(name) =>
            {
                self.copied.insert(name.clone());
            }
            Type::Vec(t) | Type::Option(t) | Type::Array(t, _) => self.copy(t),
            Type::Result(a, b) => {
                self.copy(a);
                self.copy(b);
            }
            Type::Tuple(slots) => slots.iter().for_each(|t| self.copy(t)),
            // A std collection and a generic type of the program are `Clone` when their arguments are; a handle that is
            // not one of these (`Arc<T>`) says nothing about `T`.
            Type::Parameterized(name, args)
                if is_element_container(name)
                    || is_map_container(name)
                    || self.gen.idiom.generic_type_params.contains_key(name) =>
            {
                args.iter().for_each(|t| self.copy(t))
            }
            _ => {}
        }
    }

    /// The parameters a result hands out by reference (`first(self) -> Option<&T>`), copied where a value is wanted.
    fn copy_referenced(&mut self, ty: &Type) {
        match ty {
            Type::Reference(t) => self.copy(t),
            Type::Option(t) => self.copy_referenced(t),
            _ => {}
        }
    }

    fn expr(&mut self, expr: &Expression<'ast>, wanted: Use) {
        match expr {
            Expression::Identifier { name, .. } => {
                if wanted == Use::Value && name != "self" {
                    if let Some(t) = self.borrowed_place(expr) {
                        self.copy(&t);
                    }
                }
            }
            Expression::FieldAccess { object, .. } => match self.borrowed_place(expr) {
                Some(t) if wanted == Use::Value => self.copy(&t),
                Some(_) => {}
                None => self.expr(object, Use::Read),
            },
            Expression::Index { object, index, .. } => {
                self.expr(index, Use::Read);
                match self.borrowed_place(expr) {
                    Some(t) if wanted == Use::Value => self.copy(&t),
                    Some(_) => {}
                    None => self.expr(object, Use::Read),
                }
            }
            Expression::MethodCall {
                object,
                method,
                arguments,
                ..
            } => self.method_call(object, method, arguments, wanted),
            Expression::Call {
                function,
                arguments,
                ..
            } => self.call(function, arguments),
            Expression::StructLiteral { fields, .. } => {
                fields.iter().for_each(|(_, e)| self.expr(e, Use::Value))
            }
            Expression::Tuple { elements, .. } | Expression::Array { elements, .. } => {
                elements.iter().for_each(|e| self.expr(e, Use::Value))
            }
            Expression::MapLiteral { pairs, .. } => pairs.iter().for_each(|(k, v)| {
                self.expr(k, Use::Value);
                self.expr(v, Use::Value);
            }),
            Expression::Binary { left, right, .. }
            | Expression::Range {
                start: left,
                end: right,
                ..
            } => {
                self.expr(left, Use::Read);
                self.expr(right, Use::Read);
            }
            Expression::Unary { op, operand, .. } => self.expr(
                operand,
                if *op == UnaryOp::Deref {
                    wanted
                } else {
                    Use::Read
                },
            ),
            Expression::Cast { expr, .. } => self.expr(expr, Use::Read),
            Expression::TryOp { expr, .. } | Expression::Await { expr, .. } => {
                self.expr(expr, Use::Value)
            }
            Expression::AsyncCall { expr, .. } | Expression::SpawnCall { expr, .. } => {
                self.expr(expr, Use::Value)
            }
            Expression::MacroInvocation { args, .. } => {
                args.iter().for_each(|e| self.expr(e, Use::Read))
            }
            Expression::Closure {
                parameters, body, ..
            } => {
                let outer = self.places.clone();
                parameters.iter().for_each(|p| drop(self.places.remove(p)));
                self.expr(body, Use::Value);
                self.places = outer;
            }
            Expression::Scope { body, .. } => self.expr(body, wanted),
            Expression::Select { arms, .. } => arms.iter().for_each(|a| self.expr(a.body, wanted)),
            Expression::Block { statements, .. } => self.block(statements, wanted == Use::Value),
            Expression::Literal { .. } => {}
        }
    }

    fn method_call(
        &mut self,
        object: &'ast Expression<'ast>,
        method: &str,
        arguments: &[(Option<String>, &'ast Expression<'ast>)],
        wanted: Use,
    ) {
        if is_language_level_explicit_clone(method) && arguments.is_empty() {
            // written in the program: a copy whoever holds the value
            if let Some(p) = self.place(object) {
                return self.copy(&p.ty);
            }
        }
        let receiver = self.borrowed_place(object);
        let surface = self.gen.core_surface();
        let declared = receiver
            .as_ref()
            .and_then(|t| surface.method_signature(t, method, &[]));
        let own = receiver.as_ref().and_then(|t| {
            let owner = crate::type_classification::type_to_registry_base(t)?;
            self.gen
                .lookup_method_signature_on_receiver_type(&owner, method, arguments.len())
        });
        for (i, (_, arg)) in arguments.iter().enumerate() {
            let by_value = match (&declared, &own) {
                (Some(sig), _) => sig
                    .params
                    .get(i)
                    .is_some_and(|t| !matches!(t, Type::Reference(_) | Type::MutableReference(_))),
                (None, Some(sig)) => formal_takes_value(sig, sig.arg_param_index(i)),
                (None, None) => false,
            };
            self.expr(arg, if by_value { Use::Value } else { Use::Read });
        }
        let Some(receiver) = receiver else {
            return self.expr(object, Use::Read);
        };
        if let Some(sig) = declared {
            // `&mut self` hands its result out (`pop`); any other result that holds a `T` was copied from the borrow.
            if surface.changes_receiver(&receiver, method) == Some(false) {
                if let Some(ret) = &sig.ret {
                    self.copy(ret);
                    if wanted == Use::Value {
                        self.copy_referenced(ret);
                    }
                }
            }
        } else if matches!(object, Expression::Identifier { name, .. } if name == "self") {
            // a method of this `impl`: emitted before its callers, so what it needs is known
            if let Some(needed) = self.gen.idiom.impl_methods_cloning_params.get(method) {
                self.copied.extend(needed.iter().cloned());
            }
        }
    }

    fn call(
        &mut self,
        function: &'ast Expression<'ast>,
        arguments: &[(Option<String>, &'ast Expression<'ast>)],
    ) {
        let name = super::ast_utilities::extract_function_name(function);
        let stores = crate::type_classification::is_language_level_payload_call_name(&name);
        let callable = self
            .gen
            .current_function_params
            .iter()
            .find(|p| p.name == name)
            .map(|p| p.type_.clone());
        let sig = self
            .gen
            .resolve_bare_free_call_signature(&name, arguments.len())
            .map(|r| r.sig);
        for (i, (_, arg)) in arguments.iter().enumerate() {
            let by_value = stores
                || match (&callable, &sig) {
                    (Some(Type::FunctionPointer { params, .. }), _) => {
                        params.get(i).is_some_and(|t| {
                            !matches!(t, Type::Reference(_) | Type::MutableReference(_))
                        })
                    }
                    (None, Some(sig)) => formal_takes_value(sig, i),
                    _ => false,
                };
            self.expr(arg, if by_value { Use::Value } else { Use::Read });
        }
    }

    /// The statements of a block; the last one gives the block's value when `is_value`.
    fn block(&mut self, statements: &[&'ast Statement<'ast>], is_value: bool) {
        let outer = self.places.clone();
        for (i, statement) in statements.iter().enumerate() {
            self.statement(statement, is_value && i + 1 == statements.len());
        }
        self.places = outer;
    }

    fn statement(&mut self, statement: &'ast Statement<'ast>, is_value: bool) {
        let tail = if is_value { Use::Value } else { Use::Read };
        match statement {
            Statement::Let {
                pattern,
                value,
                else_block,
                ..
            } => {
                self.expr(value, Use::Value);
                if let Some(b) = else_block {
                    self.block(b, false);
                }
                let held = self.place(value);
                self.unbind(pattern);
                if let (Pattern::Identifier(name), Some(p)) = (pattern, held) {
                    // the binding owns its copy from here on
                    self.places.insert(
                        name.clone(),
                        Place {
                            ty: p.ty,
                            borrowed: false,
                        },
                    );
                }
            }
            Statement::Const { value, .. } | Statement::Static { value, .. } => {
                self.expr(value, Use::Value)
            }
            Statement::Assignment { target, value, .. } => {
                self.expr(target, Use::Read);
                self.expr(value, Use::Value);
            }
            Statement::Return { value, .. } | Statement::Break { value, .. } => {
                if let Some(v) = value {
                    self.expr(v, Use::Value);
                }
            }
            Statement::Expression { expr, .. } => self.expr(expr, tail),
            Statement::If {
                condition,
                then_block,
                else_block,
                ..
            } => {
                self.expr(condition, Use::Read);
                self.block(then_block, is_value);
                if let Some(b) = else_block {
                    self.block(b, is_value);
                }
            }
            Statement::Match { value, arms, .. } => {
                self.expr(value, Use::Read);
                let from_borrow = self.borrowed_place(value).is_some();
                arms.iter()
                    .for_each(|arm| self.arm(value, from_borrow, arm, tail));
            }
            Statement::For {
                pattern,
                iterable,
                body,
                ..
            } => {
                self.expr(iterable, Use::Read);
                let elem = self
                    .borrowed_place(iterable)
                    .and_then(|t| CodeGenerator::extract_iterator_element_type(&t));
                let outer = self.places.clone();
                self.unbind(pattern);
                if let (Pattern::Identifier(name), Some(ty)) = (pattern, elem) {
                    self.places
                        .insert(name.clone(), Place { ty, borrowed: true });
                }
                self.block(body, false);
                self.places = outer;
            }
            Statement::While {
                condition, body, ..
            } => {
                self.expr(condition, Use::Read);
                self.block(body, false);
            }
            Statement::Loop { body, .. } => self.block(body, false),
            Statement::Defer { statement, .. } => self.statement(statement, false),
            Statement::Continue { .. } | Statement::Use { .. } => {}
        }
    }

    /// An arm of a match on a borrowed place binds references to the payloads.
    fn arm(
        &mut self,
        value: &'ast Expression<'ast>,
        from_borrow: bool,
        arm: &MatchArm<'ast>,
        wanted: Use,
    ) {
        let outer = self.places.clone();
        self.unbind(&arm.pattern);
        if from_borrow {
            let payloads = self.gen.infer_match_bound_types_owned(value, &arm.pattern);
            self.places.extend(
                payloads
                    .into_iter()
                    .map(|(name, ty)| (name, Place { ty, borrowed: true })),
            );
        }
        if let Some(guard) = arm.guard {
            self.expr(guard, Use::Read);
        }
        self.expr(arm.body, wanted);
        self.places = outer;
    }

    fn unbind(&mut self, pattern: &Pattern<'ast>) {
        let mut names = BTreeSet::new();
        self.gen.extract_pattern_bindings(pattern, &mut names);
        self.places.retain(|n, _| !names.contains(n));
    }
}

/// The formal at `index` is emitted by value.
fn formal_takes_value(sig: &crate::analyzer::FunctionSignature, index: usize) -> bool {
    match sig
        .emitted_rust_ref_params
        .as_ref()
        .and_then(|flags| flags.get(index))
    {
        Some(by_ref) => !by_ref,
        None => matches!(
            sig.param_ownership.get(index),
            Some(crate::analyzer::OwnershipMode::Owned)
        ),
    }
}
