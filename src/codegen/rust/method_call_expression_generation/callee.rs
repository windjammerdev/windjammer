//! Which method a call names, decided once by the declaration of the receiver's type, and the std lowering rules the
//! Rust backend reads for it.
//!
//! `xs.enumerate()` is the iterator's method when `xs` is a list and the program's own when `xs` is a `Deck` that declares
//! `enumerate`. Every std special form of the Rust backend asks [`Callee`] first, and what the form does comes from the
//! std declaration (`std/rust_core.wji`): a `@rust` rule of the row (`text.substring(a, b)` is `text[a..b]`), or the
//! declared parameter and result types. The name of the method decides nothing.

use crate::analyzer::SignatureRegistry;
use crate::codegen::portable::ir::{unsupported, PResult};
use crate::codegen::portable::template::{render_emit, Operands, Template, TypeRef};
use crate::ir::stdlib_tables::{
    self_type, shared_lowering, surface_type_name, MethodSig, ITERATOR,
};
use crate::parser::{Expression, Literal, Type};
use crate::stdlib_surface::lowering::{
    ContextKind, Fact, Guard, Hook, Modifier, Row, Rule, Target,
};
use crate::type_inference::FloatType;

use super::element_closure_params::is_iterator;
use crate::codegen::rust::types::is_windjammer_text_type;
use crate::codegen::rust::CodeGenerator;

/// What a method call names.
#[derive(Debug, Clone)]
pub(in crate::codegen::rust) enum Callee {
    /// A method the program, or a package it uses, declares on the receiver's type.
    Program,
    /// A std method.
    Std(StdMethod),
    /// The receiver's type is not known here, or nothing declares the method on it: the call is printed as it is written.
    Unresolved,
}

/// What is known of a receiver.
#[derive(Debug, Clone)]
pub(super) enum Receiver {
    Typed(Type),
    /// The result of a std method that the surface does not declare: a std value, of a type nothing here names. Type inference has a
    /// stand-in for it only (`text.splitn(..)` is a list, `map.into_iter()` the map), and in Rust both are iterators.
    OfStd,
    Unknown,
}

impl Receiver {
    pub(super) fn into_type(self) -> Option<Type> {
        match self {
            Receiver::Typed(t) => Some(t),
            Receiver::OfStd | Receiver::Unknown => None,
        }
    }
}

/// The operands of a `@rust` rule: the receiver and the arguments as the Rust backend prints them.
struct RustOperands<'a> {
    receiver: &'a str,
    args: &'a [String],
    /// The Rust name of the call's result type, for a rule that names it (`{R.rust}`).
    result: Option<&'a str>,
}

impl Operands for RustOperands<'_> {
    fn receiver(&mut self, place: bool, modifier: Option<Modifier>) -> PResult<String> {
        if place || modifier.is_some() {
            return unsupported("a `@rust` rule prints its receiver as it is");
        }
        Ok(self.receiver.to_string())
    }

    fn arg(&mut self, index: usize, modifier: Option<Modifier>) -> PResult<String> {
        match (self.args.get(index), modifier) {
            (Some(a), None) => Ok(a.clone()),
            (_, Some(_)) => unsupported(
                "a `@rust` rule prints its arguments by their declared types, without a modifier",
            ),
            (None, None) => unsupported(format!("the call has no argument {index}")),
        }
    }

    fn fact(&mut self, of: TypeRef, fact: Fact) -> PResult<String> {
        match (of, fact, self.result) {
            (TypeRef::Result, Fact::Rust, Some(ty)) => Ok(ty.to_string()),
            _ => unsupported(format!(
                "the type fact `{}` is not known for this call",
                fact.name()
            )),
        }
    }
}

/// A std method as its declaration describes it for one receiver.
#[derive(Debug, Clone)]
pub(in crate::codegen::rust) struct StdMethod {
    receiver: Type,
    /// The declared parameters and result, with the receiver's type arguments filled in.
    pub(super) declared: MethodSig,
    /// The row of the lowering table; `None` for a std type without rows (`Duration`).
    row: Option<&'static Row>,
    /// The method is the iterator's, called on a collection.
    adapts_collection: bool,
}

impl StdMethod {
    /// The result takes its type from the context, as a collection (`collect`).
    pub(super) fn gathers_into_context(&self) -> bool {
        self.row
            .is_some_and(|r| r.from_context == Some(ContextKind::Collection))
    }

    /// The value's text (`to_string`).
    pub(in crate::codegen::rust) fn is_text_of_value(&self) -> bool {
        self.row.is_some_and(|r| {
            r.rules
                .values()
                .flatten()
                .any(|rule| matches!(rule, Rule::Hook(Hook::Display)))
        })
    }

    /// The call iterates the collection it is written on: `xs.enumerate()` is `xs.iter().enumerate()`.
    pub(super) fn iterates_receiver(&self) -> bool {
        self.adapts_collection && self.declared.ret.as_ref().is_some_and(is_iterator)
    }
}

impl<'ast> CodeGenerator<'ast> {
    /// The method `object.method(..)` names.
    pub(in crate::codegen::rust) fn method_callee(
        &self,
        object: &Expression<'ast>,
        method: &str,
    ) -> Callee {
        if !self.names_std_method(object, method) {
            return Callee::Unresolved;
        }
        self.callee_on(self.receiver(object), object, method)
    }

    /// Whether some std type declares a method of this name and the call is one on a value.
    fn names_std_method(&self, object: &Expression<'ast>, method: &str) -> bool {
        self.core_surface().declares_method(method) && !self.is_function_path(object)
    }

    /// `strings` in `strings.split(..)`, `Deck` in `Deck.new()`: the call is a function of a module or a type, not a method.
    fn is_function_path(&self, object: &Expression<'ast>) -> bool {
        matches!(object, Expression::Identifier { name, .. } if self.identifier_is_static_call_root(name))
    }

    /// The name of a receiver's type where the type itself is not inferred. A chain has none: its type is what its last call
    /// gives.
    fn receiver_type_name(&self, object: &Expression<'ast>) -> Option<String> {
        match object {
            Expression::MethodCall { .. } => None,
            _ => self
                .mc_infer_method_receiver_type_name(object)
                .or_else(|| self.infer_type_name(object)),
        }
    }

    /// Reports a call whose receiver's type is not known here (`debug_env::unknown_receiver`). Such a call is refused once the
    /// compiler types every receiver; until then `tests/unknown_receiver_ratchet_test.rs` holds their number to a ceiling.
    pub(super) fn report_unknown_receiver(&self, object: &Expression<'ast>, method: &str) {
        crate::debug_env::unknown_receiver(|| {
            let unknown = !self.is_function_path(object)
                && matches!(self.receiver(object), Receiver::Unknown)
                && self.receiver_type_name(object).is_none();
            let location = object.location();
            let at = location.as_ref().filter(|_| unknown)?;
            Some(format!(
                "{}:{}:{}\t{method}",
                at.file.display(),
                at.line,
                at.column
            ))
        });
    }

    /// The method a call names on this receiver.
    fn callee_on(&self, receiver: Receiver, object: &Expression<'ast>, method: &str) -> Callee {
        let surface = self.core_surface();
        let type_name = self.receiver_type_name(object);
        if self.type_defines_own_method(type_name.as_deref(), method) {
            return Callee::Program;
        }
        let bare = |name: &str| Type::Parameterized(name.to_string(), Vec::new());
        // a std value of a type the surface does not name: the one std type that declares the method
        let sole = |declarers: &[String]| match declarers {
            [only] if !surface.is_static(only, method) => Some(bare(only)),
            _ => None,
        };
        let receiver = match (receiver, type_name) {
            (Receiver::Typed(t), _) => Some(t),
            (Receiver::OfStd, _) => sole(surface.declarers(method)),
            (Receiver::Unknown, Some(name)) => Some(bare(&name)),
            // never by the method's name: the call is printed as it is written, and rustc finds the method by the real type
            (Receiver::Unknown, None) => None,
        };
        let Some(receiver) = receiver else {
            return Callee::Unresolved;
        };
        if self.type_defines_own_method(Self::type_to_name(&receiver).as_deref(), method) {
            return Callee::Program;
        }
        let (Some(name), Some(declared)) = (
            self.std_type_name(&receiver),
            surface.method_signature(&receiver, method, &[]),
        ) else {
            return Callee::Unresolved;
        };
        Callee::Std(StdMethod {
            row: shared_lowering()
                .lookup_declared(name, method)
                .map(|(_, row)| row),
            adapts_collection: surface.iterates_by_reference(&receiver, method),
            declared,
            receiver,
        })
    }

    /// The std type a type is, by its declared name in `std/rust_core.wji`. A `List` or `Duration` that this program or a package
    /// declares is that type, not std's.
    fn std_type_name(&self, t: &Type) -> Option<&'static str> {
        let own = matches!(super::reference_depth(t).1, Type::Custom(n) | Type::Parameterized(n, _) if self.is_unit_declared_type(n) || self.idiom.dependency_imported_types.contains(n));
        if own {
            None
        } else {
            surface_type_name(t)
        }
    }

    /// What is known of a receiver. Each call of a chain is read from its declaration, so an iterator is an iterator here, not the
    /// list type inference stands in for one; the rest is inferred.
    pub(super) fn receiver(&self, object: &Expression<'ast>) -> Receiver {
        let mut undeclared_std = false;
        match object {
            Expression::Range { .. } => {
                return Receiver::Typed(Type::Parameterized(
                    ITERATOR.to_string(),
                    vec![Type::Infer],
                ))
            }
            Expression::MethodCall {
                object: inner,
                method,
                ..
            } if !self.is_function_path(inner) => {
                // one walk down the chain: the callee and the trust in its type are read from the same receiver
                let receiver = self.receiver(inner);
                let of_std = match &receiver {
                    Receiver::Typed(t) => self.std_type_name(t).is_some(),
                    Receiver::OfStd => true,
                    Receiver::Unknown => false,
                };
                match if self.names_std_method(inner, method) {
                    self.callee_on(receiver, inner, method)
                } else {
                    Callee::Unresolved
                } {
                    // a std type the call is declared to give (`xs.map(f)` is an iterator, whatever `f` gives)
                    Callee::Std(StdMethod {
                        declared: MethodSig { ret: Some(ret), .. },
                        ..
                    }) if self.std_type_name(&ret).is_some() => return Receiver::Typed(ret),
                    Callee::Unresolved => undeclared_std = of_std,
                    _ => {}
                }
            }
            _ => {}
        }
        match self.infer_expression_type(object) {
            Some(t) if undeclared_std && self.std_type_name(&t).is_some() => Receiver::OfStd,
            Some(t) => Receiver::Typed(t),
            None => self
                .std_call_local_type(object)
                .map_or(Receiver::Unknown, Receiver::Typed),
        }
    }

    /// For the payload default of a receiver whose type is not known here ([`Self::is_payload_default`]): the std types that
    /// declare `method`, when theirs are the only declarations the program can see. One type of the program, of a package or
    /// of another std module that declares the name too, and there are none.
    fn std_declarers(&self, method: &str) -> &'static [String] {
        let declarers = self.core_surface().declarers(method);
        let elsewhere = |registry: &SignatureRegistry| {
            registry.another_type_declares_method(method, |owner| {
                self.core_surface().declares_type(owner)
            })
        };
        let declared_elsewhere = elsewhere(&self.signature_registry)
            || self
                .global_signature_registry
                .as_deref()
                .is_some_and(elsewhere)
            || self
                .struct_method_ast_formal_param_types
                .values()
                .any(|methods| methods.contains_key(method));
        if declared_elsewhere {
            &[]
        } else {
            declarers
        }
    }

    /// The std method `object.method(..)` names, if it names one.
    pub(in crate::codegen::rust) fn std_method(
        &self,
        object: &Expression<'ast>,
        method: &str,
    ) -> Option<StdMethod> {
        match self.method_callee(object, method) {
            Callee::Std(m) => Some(m),
            Callee::Program | Callee::Unresolved => None,
        }
    }

    /// The template of the `@rust` rule that applies to a call; `None`: the call is the Rust method of the same name.
    /// `vs_zero`: the call is compared with the literal `0`, and the rule is the text of `call == 0`.
    fn rust_template(
        &self,
        callee: &StdMethod,
        object: &Expression<'ast>,
        arguments: &[(Option<String>, &'ast Expression<'ast>)],
        vs_zero: bool,
    ) -> Option<(&'static str, &'static Row)> {
        let row = callee.row?;
        let is_text = |e: &Expression<'ast>| {
            self.infer_expression_type(e)
                .is_some_and(|t| is_windjammer_text_type(super::reference_depth(&t).1))
        };
        // the elements and the values given for one are texts, by their types
        let texts = || {
            self.type_is_string_element_vec(&callee.receiver)
                && arguments.iter().all(|(_, e)| is_text(e))
        };
        // a list literal, or a local that holds one, is an array of `&str`
        let literal_list = || {
            matches!(object, Expression::Array { .. }) || matches!(callee.receiver, Type::Array(..))
        };
        let holds = |g: Guard| match g {
            Guard::ElemStr => texts() && literal_list(),
            Guard::ElemText => texts() && !literal_list(),
            Guard::VsZero => vs_zero,
            _ => false,
        };
        match row.select(Target::Rust, holds)? {
            Rule::Emit { template, .. } => Some((template, row)),
            _ => None,
        }
    }

    /// The Rust text of a std call whose declaration has a `@rust` rule for it, from the operands as they are printed for
    /// the plain call. `None`: the plain call.
    pub(super) fn lower_by_std_rule(
        &self,
        callee: &StdMethod,
        object: &Expression<'ast>,
        arguments: &[(Option<String>, &'ast Expression<'ast>)],
        receiver: &str,
        args: &[String],
    ) -> Option<String> {
        if arguments.len() != callee.declared.params.len() || args.len() != arguments.len() {
            return None;
        }
        let (template, row) = self.rust_template(callee, object, arguments, false)?;
        let operands: Vec<String> = callee
            .declared
            .params
            .iter()
            .zip(args)
            .zip(arguments)
            .map(|((ty, text), (_, expr))| self.rule_operand(ty, text, expr))
            .collect();
        let text = render_emit(
            template,
            &row.params,
            &mut RustOperands {
                receiver,
                args: &operands,
                result: None,
            },
        )
        .ok()?;
        match &callee.declared.ret {
            Some(Type::Reference(pointee)) if is_windjammer_text_type(pointee) => {
                Some(self.text_place_as_value(text))
            }
            _ => Some(text),
        }
    }

    /// An argument in the form its declared parameter type asks a template for: an index as `usize`, a `&T` parameter as
    /// the value behind the borrow.
    fn rule_operand(&self, declared: &Type, printed: &str, expr: &Expression<'ast>) -> String {
        match declared {
            Type::Reference(_) => Self::place_behind_borrow(printed).to_string(),
            t if crate::codegen::rust::type_casting::type_is_usize(t) => {
                let mut index = super::idiom_lowering::usize_bound(
                    &crate::codegen::rust::expression_utilities::strip_shared_borrow_prefix(
                        printed,
                    ),
                );
                self.maybe_cast_index_to_usize(&mut index, expr);
                index
            }
            _ => printed.to_string(),
        }
    }

    /// A place of type `str` (`text[a..b]`) where a value is wanted: the owned text, or a borrow of it.
    fn text_place_as_value(&self, place: String) -> String {
        let needs_owned = self.in_match_arm_needing_string
            || self.coerce_string_literals_to_owned
            || self.in_owned_value_context
            || self.in_call_argument_generation
            || (self.in_expression_context
                && crate::codegen::rust::string_utilities::return_type_expects_owned_string(
                    &self.current_function_return_type,
                ));
        if needs_owned {
            return format!("({place}).to_string()");
        }
        // Chained receiver (`substring(..).trim()`): emit bare slice so precedence
        // yields `(text[s..e]).trim()`, not `&(text[s..e].trim())`.
        if self.in_field_access_object {
            return place;
        }
        // Standalone / `let` binding: bare `[s..e]` is unsized — emit `&str`.
        format!("&{place}")
    }

    /// A std call that is its receiver, by its rule (`text.as_str()`: one string type).
    pub(in crate::codegen::rust) fn is_identity_call(
        &self,
        object: &Expression<'ast>,
        method: &str,
        arguments: &[(Option<String>, &'ast Expression<'ast>)],
    ) -> bool {
        arguments.is_empty()
            && self.core_surface().has_rule(Target::Rust, method)
            && self
                .std_method(object, method)
                .and_then(|m| self.rust_template(&m, object, arguments, false))
                .is_some_and(|(text, _)| Template::parse(text).is_ok_and(|t| t.is_receiver_alone()))
    }

    /// The program's own method, called by a name whose std method has a Rust text of its own (`deck.as_str()`).
    pub(in crate::codegen::rust) fn is_own_method_with_a_std_rule(
        &self,
        object: &Expression<'ast>,
        method: &str,
    ) -> bool {
        self.core_surface().has_rule(Target::Rust, method)
            && matches!(self.method_callee(object, method), Callee::Program)
    }

    /// `call == 0` for a std call whose declaration has a rule for the comparison (`xs.len() == 0` is `xs.is_empty()`), with
    /// the receiver printed by `receiver`.
    pub(in crate::codegen::rust) fn lower_comparison_with_zero(
        &mut self,
        call: &Expression<'ast>,
    ) -> Option<String> {
        let Expression::MethodCall {
            object,
            method,
            arguments,
            ..
        } = call
        else {
            return None;
        };
        if !arguments.is_empty() || !self.core_surface().has_rule(Target::Rust, method) {
            return None;
        }
        let callee = self.std_method(object, method)?;
        let (template, row) = self.rust_template(&callee, object, arguments, true)?;
        let prev = self.in_field_access_object;
        self.in_field_access_object = true;
        let receiver = self.generate_expression(object);
        self.in_field_access_object = prev;
        render_emit(
            template,
            &row.params,
            &mut RustOperands {
                receiver: &receiver,
                args: &[],
                result: None,
            },
        )
        .ok()
    }

    /// A call of a std function (`min(a, b)` with `use std::cmp::min`, `cmp::min(a, b)` with `use std::cmp`) whose declaration
    /// has a `@rust` rule for these arguments. A name std does not own, by the file's imports, is another function.
    pub(in crate::codegen::rust) fn lower_std_function(
        &mut self,
        func_name: &str,
        arguments: &[(Option<String>, &'ast Expression<'ast>)],
    ) -> Option<String> {
        let (head, rest) = func_name.split_at(func_name.find("::").unwrap_or(func_name.len()));
        let path = match self.imported_fn_names.get(head) {
            Some(import) if !self.identifier_is_local_binding(head) => format!("{import}{rest}"),
            _ => func_name.to_string(),
        };
        let (owner, function) = path.rsplit_once("::")?;
        let (_, row) = shared_lowering().static_row(owner, function)?;
        if row.rules(Target::Rust).is_empty() || row.params.len() != arguments.len() {
            return None;
        }
        let float = self.common_float_type(arguments);
        let Rule::Emit { template, .. } = row.select(Target::Rust, |g| {
            matches!(g, Guard::ResFloat) && float.is_some()
        })?
        else {
            return None;
        };
        let result = float.as_ref().map(|t| self.type_to_rust(t));
        let prev = std::mem::replace(&mut self.assignment_float_target_type, float);
        let args: Vec<String> = arguments
            .iter()
            .map(|(_, e)| self.generate_expression(e))
            .collect();
        self.assignment_float_target_type = prev;
        render_emit(
            template,
            &row.params,
            &mut RustOperands {
                receiver: "",
                args: &args,
                result: result.as_deref(),
            },
        )
        .ok()
    }

    /// The one float type of the arguments of `f<T>(a: T, b: T)`; `None` when they are no floats. An operand with a width gives
    /// it to a literal next to it; literals alone have the width the call is assigned to, `f64` by default.
    fn common_float_type(
        &self,
        arguments: &[(Option<String>, &'ast Expression<'ast>)],
    ) -> Option<Type> {
        let is_float = |e: &Expression<'ast>| {
            matches!(
                e,
                Expression::Literal {
                    value: Literal::Float(_),
                    ..
                }
            ) || self.float_class_for_binary_operand(e).is_some()
                || matches!(self.infer_expression_type(e), Some(Type::Float))
        };
        if !arguments.iter().any(|(_, e)| is_float(e)) {
            return None;
        }
        let known = arguments
            .iter()
            .filter(|(_, e)| !matches!(e, Expression::Literal { .. }))
            .find_map(|(_, e)| self.float_class_for_binary_operand(e));
        match known {
            Some(FloatType::F32) => Some(Type::Custom("f32".into())),
            Some(FloatType::F64) => Some(Type::Float),
            Some(FloatType::Unknown) | None => self
                .assignment_float_target_type
                .clone()
                .or(Some(Type::Float)),
        }
    }

    /// `strings.chars(t).collect()`: a function that returns the pieces as a list, which is no iterator in Rust.
    pub(super) fn gathers_a_returned_collection(
        &self,
        callee: &StdMethod,
        object: &Expression<'ast>,
    ) -> bool {
        let returned = match object {
            Expression::Call { .. } => true,
            Expression::MethodCall {
                object: owner,
                method,
                ..
            } => {
                self.is_function_path(owner)
                    || matches!(self.method_callee(owner, method), Callee::Program)
            }
            _ => false,
        };
        returned && callee.gathers_into_context() && callee.adapts_collection
    }

    /// `it.next()`, `it.last()`, `it.nth(2)`: the declaration hands back one of the iterator's own items. The item's type.
    pub(super) fn handed_back_item(&self, expr: &Expression<'ast>) -> Option<Type> {
        let Expression::MethodCall { object, method, .. } = expr else {
            return None;
        };
        if !self.hands_back_item(method)
            || matches!(self.method_callee(object, method), Callee::Program)
        {
            return None;
        }
        match self.infer_expression_type(object)? {
            Type::Vec(item) => Some(*item),
            _ => None,
        }
    }

    /// The arguments declared as functions whose result the call keeps as an owned value: the error of the std's own `Result`
    /// (`map_err(f)`), or the text a method of the program declares (`f: fn(int) -> string`).
    pub(super) fn arguments_giving_owned_text(
        &self,
        callee: Option<&StdMethod>,
        object: &Expression<'ast>,
        method: &str,
        arguments: &[(Option<String>, &'ast Expression<'ast>)],
    ) -> Vec<usize> {
        let gives = |declared: &Type, wanted: &dyn Fn(&Type) -> bool| matches!(declared, Type::FunctionPointer { return_type: Some(r), .. } if wanted(r));
        let indices = |params: &[Type], wanted: &dyn Fn(&Type) -> bool| {
            params
                .iter()
                .enumerate()
                .filter(|(_, declared)| gives(declared, wanted))
                .map(|(i, _)| i)
                .collect()
        };
        if let Some(callee) = callee {
            let Some(Type::Result(_, error)) = &callee.declared.ret else {
                return Vec::new();
            };
            return indices(&callee.declared.params, &|r| {
                r == &**error && matches!(r, Type::Generic(_))
            });
        }
        let Some(signature) = self.mc_resolve_method_call_signature(object, method, arguments)
        else {
            return Vec::new();
        };
        let params = signature
            .formal_param_types
            .get(usize::from(signature.has_self_receiver)..)
            .unwrap_or_default();
        indices(params, &is_windjammer_text_type)
    }

    /// Is `object.method(d)` the payload default of an `Option` or `Result` by its declaration? A piece of text handed back by
    /// an iterator (`lines().next()`) is an `Option`, whatever its receiver is.
    pub(super) fn is_payload_default(&self, object: &Expression<'ast>, method: &str) -> bool {
        let receiver = self.receiver(object).into_type();
        let piece = || Type::Option(Box::new(Type::Reference(Box::new(Type::String))));
        let Some(receiver) =
            receiver.or_else(|| self.receiver_is_text_iterator_next(object).then(piece))
        else {
            // the type is not known: every declaration the program can see says so
            let declarers = self.std_declarers(method);
            let says_so = |name: &String| {
                let open = self
                    .core_surface()
                    .declared(name, method)
                    .map(|(generics, ..)| self_type(name, &generics));
                self.declares_payload_default(open.as_ref(), method, false)
            };
            return !declarers.is_empty() && declarers.iter().all(says_so);
        };
        self.declares_payload_default(
            Some(super::idiom_lowering::peel_ref(&receiver)),
            method,
            false,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::{Item, Statement};
    use crate::CompilationTarget;

    fn generator() -> CodeGenerator<'static> {
        CodeGenerator::new(SignatureRegistry::new(), CompilationTarget::Rust)
    }

    /// The expression `src`, parsed.
    fn expr(src: &str) -> &'static Expression<'static> {
        let tokens = crate::lexer::Lexer::new(&format!("fn f() {{ let v = {src} }}"))
            .tokenize_with_locations();
        let parser = Box::leak(Box::new(crate::parser::Parser::new(tokens)));
        let program = Box::leak(Box::new(parser.parse().expect("parse")));
        for item in &program.items {
            if let Item::Function { decl, .. } = item {
                if let Some(Statement::Let { value, .. }) = decl.body.first() {
                    return value;
                }
            }
        }
        panic!("no expression in `{src}`");
    }

    fn callee(g: &CodeGenerator<'static>, src: &str) -> Callee {
        let Expression::MethodCall { object, method, .. } = expr(src) else {
            panic!("`{src}` is no method call")
        };
        g.method_callee(object, method)
    }

    fn own(g: &mut CodeGenerator<'static>, ty: &str, method: &str) {
        g.struct_method_ast_formal_param_types
            .entry(ty.to_string())
            .or_default()
            .insert(method.to_string(), Default::default());
    }

    #[test]
    fn the_receivers_type_decides_whose_method_it_is() {
        let mut g = generator();
        g.local_var_types
            .insert("xs".into(), Type::Vec(Box::new(Type::Int)));
        g.local_var_types
            .insert("d".into(), Type::Custom("Deck".into()));
        own(&mut g, "Deck", "enumerate");
        assert!(matches!(callee(&g, "xs.enumerate()"), Callee::Std(m) if m.iterates_receiver()));
        assert!(matches!(callee(&g, "d.enumerate()"), Callee::Program));
        assert!(
            matches!(callee(&g, "d.len()"), Callee::Unresolved),
            "a type that declares no `len` has none of the std's"
        );
        // a type with a std name is the program's own when the program declares it, in this file or another
        g.local_var_types.insert(
            "own".into(),
            Type::Parameterized("List".into(), vec![Type::Int]),
        );
        assert!(matches!(callee(&g, "own.len()"), Callee::Std(_)));
        g.idiom
            .imported_crate_types
            .insert("List".into(), Default::default());
        assert!(matches!(callee(&g, "own.len()"), Callee::Unresolved));
    }

    #[test]
    fn a_chain_is_read_from_its_declarations() {
        let mut g = generator();
        g.local_var_types
            .insert("xs".into(), Type::Vec(Box::new(Type::Int)));
        g.local_var_types.insert("s".into(), Type::String);
        for iterator in [
            "xs.map(f).enumerate()",
            "s.split(\",\").enumerate()",
            "s.chars().enumerate()",
            "(0..3).enumerate()",
        ] {
            assert!(
                matches!(callee(&g, iterator), Callee::Std(m) if !m.iterates_receiver()),
                "{iterator}"
            );
        }
        // no declaration for `splitn`: its result is some std value, whose `collect` is the iterator's
        assert!(
            matches!(callee(&g, "s.splitn(2, \",\").collect()"), Callee::Std(m) if m.gathers_into_context() && !m.adapts_collection)
        );
    }

    #[test]
    fn an_unknown_receiver_has_no_method_whoever_declares_it() {
        let mut g = generator();
        for call in ["x.collect()", "x.contains(1)", "x.substring(0, 1)"] {
            assert!(
                matches!(callee(&g, call), Callee::Unresolved),
                "one or several std types declare it: `{call}`"
            );
        }
        g.local_var_types
            .insert("x".into(), Type::Vec(Box::new(Type::Int)));
        assert!(
            matches!(callee(&g, "x.map(f).collect()"), Callee::Std(m) if m.gathers_into_context())
        );
    }

    #[test]
    fn a_function_of_a_module_is_no_method() {
        let mut g = generator();
        g.runtime_std_module_imports.insert("strings".into());
        assert!(matches!(
            callee(&g, "strings.substring(s, 0, 1)"),
            Callee::Unresolved
        ));
    }

    #[test]
    fn a_std_function_is_the_one_the_file_imports() {
        let mut g = generator();
        let args = [(None, expr("1.5")), (None, expr("2.5"))];
        let args: Vec<(Option<String>, &'static Expression<'static>)> = args.to_vec();
        assert_eq!(
            g.lower_std_function("min", &args),
            None,
            "no import: some other `min`"
        );
        g.imported_fn_names.insert("min".into(), "ops::min".into());
        assert_eq!(
            g.lower_std_function("min", &args),
            None,
            "the program's own module"
        );
        g.imported_fn_names
            .insert("min".into(), "std::cmp::min".into());
        assert_eq!(
            g.lower_std_function("min", &args).as_deref(),
            Some("f64::min(1.5_f64, 2.5_f64)")
        );
        let ints: Vec<(Option<String>, &'static Expression<'static>)> =
            vec![(None, expr("1")), (None, expr("2"))];
        assert_eq!(
            g.lower_std_function("min", &ints),
            None,
            "an integer has the total order Rust's own `min` asks for"
        );
    }
}
