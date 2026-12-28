//! `map.get(key).unwrap_or("")` over a map of owned text: the value is a borrowed `&String` in Rust and an
//! owned piece of text in Windjammer, so a default that is owned text is applied to a clone of the stored value.
//! `map.get(key) ?? []` is the same for any default that makes a value of its own.

use crate::parser::*;

use crate::codegen::rust::CodeGenerator;

impl<'ast> CodeGenerator<'ast> {
    /// A call on an `Option<&T>` whose declared parameter (`std/rust_core.wji`) is the option's payload, given an owned
    /// `T` (`map.get(k).unwrap_or("")`, `outer.get(k).unwrap_or(HashMap::new())`): the call yields an owned `T`,
    /// the stored value cloned. `T` is text or a standard collection. Returns that owned type.
    pub(in crate::codegen::rust) fn ref_default_call_type(
        &self,
        object: &Expression<'ast>,
        method: &str,
        arguments: &[(Option<String>, &'ast Expression<'ast>)],
    ) -> Option<Type> {
        let [(_, arg)] = arguments else { return None };
        // only a method the surface declares on `Option` can qualify: ask that before inferring the receiver, whose
        // type walks the whole call chain (once per link, that is exponential in a long builder chain)
        self.core_surface().declared("Option", method)?;
        if let Some(built) = Self::built_default(arg) {
            return self.built_default_call_type(object, method, built);
        }
        // a variable that holds the value itself, not a view of one
        if matches!(arg, Expression::Identifier { name, .. } if self.binding_emits_owned_value(name)) {
            if let Some(owned) = self.built_default_call_type(object, method, arg) {
                return Some(owned);
            }
        }
        let literal_text = matches!(arg, Expression::Literal { value: Literal::String(_), .. });
        let new_collection = matches!(arg, Expression::Call { function, arguments, .. }
            if arguments.is_empty() && matches!(function, Expression::FieldAccess { .. } | Expression::Identifier { .. }));
        if !literal_text && !new_collection && !matches!(self.infer_expression_type(arg), Some(Type::String)) {
            return None;
        }
        let recv = self.infer_expression_type(object)?;
        let Type::Option(payload) = &recv else { return None };
        let Type::Reference(target) = payload.as_ref() else { return None };
        let head_matches = |t: &Type| crate::type_classification::type_to_registry_base(t) == crate::type_classification::type_to_registry_base(target);
        let owned_default = if new_collection {
            self.infer_expression_type(arg).is_some_and(|t| head_matches(&t))
        } else {
            crate::codegen::rust::types::is_windjammer_text_type(target)
        };
        let cloneable = crate::codegen::rust::types::is_windjammer_text_type(target)
            || crate::type_classification::type_is_vec_container(target)
            || matches!(target.as_ref(), Type::Parameterized(n, _) | Type::Custom(n) if crate::type_classification::is_map_type_name(n));
        (owned_default && cloneable && self.core_surface().method_signature(&recv, method, &[])?.params.first() == Some(payload.as_ref()))
            .then(|| target.as_ref().clone())
    }

    /// The value a default makes where it is written: a list, a struct, a tuple, or the body of the closure that `??`
    /// wraps around any default that isn't a plain literal or variable.
    fn built_default<'e>(arg: &'e Expression<'ast>) -> Option<&'e Expression<'ast>> {
        match arg {
            Expression::Closure { body, .. } => Some(body),
            Expression::Array { .. } | Expression::MapLiteral { .. } | Expression::StructLiteral { .. } | Expression::Tuple { .. } => Some(arg),
            _ if crate::codegen::rust::call_site_borrow::expression_is_vec_macro_literal(arg) => Some(arg),
            _ => None,
        }
    }

    /// The owned `T` of a call on an `Option<&T>` whose default is a value of its own (`T`, never a borrowed one).
    fn built_default_call_type(
        &self,
        object: &Expression<'ast>,
        method: &str,
        built: &Expression<'ast>,
    ) -> Option<Type> {
        let target = self.borrowed_payload_of_default(object, method)?;
        let literal =
            !matches!(built, Expression::Closure { .. }) && Self::built_default(built).is_some();
        let owned = literal
            || matches!(self.infer_expression_type(built), Some(t) if !matches!(t, Type::Reference(_) | Type::MutableReference(_)));
        owned.then_some(target)
    }

    /// The `T` of a receiver `Option<&T>` when `method`'s declared parameter is that payload, or a closure making it.
    fn borrowed_payload_of_default(&self, object: &Expression<'ast>, method: &str) -> Option<Type> {
        let recv = self.infer_expression_type(object)?;
        let Type::Option(payload) = &recv else { return None };
        let Type::Reference(target) = payload.as_ref() else { return None };
        let signature = self.core_surface().method_signature(&recv, method, &[])?;
        let takes_payload = match signature.params.first()? {
            Type::FunctionPointer { params, return_type: Some(made), .. } => params.is_empty() && made == payload,
            declared => declared == payload.as_ref(),
        };
        takes_payload.then(|| target.as_ref().clone())
    }

    /// Whether `object` is `producer(..).<adapters>.next()` (or `last`, `nth`) over an iterator the surface declares to
    /// yield `&str` pieces (`split`, `lines`, `split_whitespace`), through adapters that keep the item.
    fn option_of_text_piece(&self, object: &Expression<'ast>) -> bool {
        let surface = self.core_surface();
        let keeps_item = |method: &str| {
            matches!(surface.declared(crate::ir::stdlib_tables::ITERATOR, method),
                Some((generics, _, _, Some(Type::Parameterized(_, p))))
                    if matches!((p.as_slice(), generics.first()), ([Type::Generic(x) | Type::Custom(x)], Some(t)) if x == t))
        };
        let Expression::MethodCall { object: mut cur, method, .. } = object else { return false };
        // the consumer hands back one item: `Option<T>` over the iterator's own `T`
        let hands_back_item = matches!(surface.declared(crate::ir::stdlib_tables::ITERATOR, method),
            Some((generics, _, _, Some(Type::Option(r)))) if matches!((r.as_ref(), generics.first()), (Type::Generic(x) | Type::Custom(x), Some(t)) if x == t));
        if !hands_back_item {
            return false;
        }
        while let Expression::MethodCall { object: inner, method, .. } = cur {
            if keeps_item(method) {
                cur = inner;
                continue;
            }
            return matches!(surface.unique_iterator_item(method),
                Some(Type::Reference(t)) if crate::codegen::rust::types::is_windjammer_text_type(&t));
        }
        false
    }

    /// Whether `object` is an `Option<&str>`, which owns its payload by `to_string`, not `cloned`.
    fn is_option_of_str(&self, object: &Expression<'ast>) -> bool {
        self.option_of_text_piece(object)
            || matches!(self.infer_expression_type(object), Some(Type::Option(p))
                if matches!(crate::codegen::rust::collection_detection::peel_type_reference(&p), Type::Custom(n) if n == "str"))
    }

    /// `opt.unwrap_or(owned)` over `Option<&T>` becomes `opt.cloned().unwrap_or(owned)`.
    pub(super) fn mc_lower_ref_text_option_default(
        &self,
        object: &Expression<'ast>,
        method: &str,
        arguments: &[(Option<String>, &'ast Expression<'ast>)],
        args: &[String],
        obj_str: &str,
    ) -> Option<String> {
        // a borrowed default that is copied where it stands gives a value of its own too
        if let ([(_, Expression::Identifier { name, .. })], [text]) = (arguments, args) {
            if let Some(payload) = self
                .binding_is_known_borrow(name)
                .then(|| self.borrowed_payload_of_default(object, method))
                .flatten()
            {
                let is_text = crate::codegen::rust::types::is_windjammer_text_type(&payload);
                if is_text && !self.is_option_of_str(object) {
                    let copied = text.ends_with(".clone()") || text.ends_with(".to_string()");
                    let copy = if copied { "" } else { ".to_string()" };
                    return Some(format!("{obj_str}.cloned().{method}({text}{copy})"));
                }
                if !is_text && text.ends_with(".clone()") {
                    return Some(format!("{obj_str}.cloned().{method}({text})"));
                }
            }
        }
        if args.len() != 1 || obj_str.ends_with(".cloned()") || obj_str.ends_with(".copied()") || obj_str.ends_with(".map(|s| s.to_string())") || self.ref_default_call_type(object, method, arguments).is_none() {
            return None;
        }
        let of_reference = match self.infer_expression_type(object) {
            Some(Type::Option(p)) if self.is_type_copy(crate::codegen::rust::collection_detection::peel_type_reference(&p)) => ".copied()",
            _ => ".cloned()",
        };
        // `Option<&str>` (`strip_suffix`) owns its payload by `to_string`; `Option<&String>`/`&Vec`/`&Map` by `cloned`.
        // `text.split(sep).last()`: the declaration of the producer says its pieces are `&str` (the receiver's inferred
        // item type is a stand-in), and `Option<&str>` owns its payload by `to_string`, as `Option<&&str>` does.
        let target_is_str = self.is_option_of_str(object);
        let own = if target_is_str {
            ".map(|s| s.to_string())"
        } else {
            of_reference
        };
        // the payload is now owned text, so the default must be too: a borrowed piece of text (`&str` parameter) is copied
        let default = match arguments.first() {
            Some((_, arg)) if target_is_str && self.expression_produces_str_ref(arg) => {
                format!("{}.to_string()", args[0].strip_suffix(".clone()").unwrap_or(&args[0]))
            }
            _ => args[0].clone(),
        };
        Some(format!("{obj_str}{own}.{method}({default})"))
    }
}

/// Call types read from the declarations of the core surface (`std/rust_core.wji`).
impl<'ast> CodeGenerator<'ast> {
    /// The type of a call with one written type argument: the declared result where the method has a type parameter of its
    /// own (`s.parse::<f64>()` is `Result<f64, String>`), else the type written (`collect::<Vec<char>>()`).
    pub(in crate::codegen::rust) fn turbofish_call_type(
        &self,
        object: &Expression,
        method: &str,
        type_args: Option<&[Type]>,
    ) -> Option<Type> {
        let Some([written]) = type_args else {
            return None;
        };
        self.infer_expression_type(object)
            .and_then(|receiver| {
                self.core_surface()
                    .turbofish_result(&receiver, method, written)
            })
            .or_else(|| {
                crate::type_classification::type_to_registry_base(written)
                    .is_some()
                    .then(|| written.clone())
            })
    }

    /// The type of a call that looks one element up (`xs.first()`, `xs.find(p)`, `xs.filter(p).last()`):
    /// `Option<&T>` where the elements are iterated by reference. `receiver_type` is the inferred type of `object`. `None`
    /// for any other call, and where a closure's result decides the element (`xs.map(f).find(p)`).
    pub(in crate::codegen::rust) fn declared_element_option(
        &self,
        object: &Expression,
        receiver_type: &Type,
        method: &str,
    ) -> Option<Type> {
        self.core_surface().element_lookup(receiver_type, method)?;
        let looked_up_in = self.declared_iterated_type(object, receiver_type, method)?;
        self.core_surface().element_lookup(&looked_up_in, method)
    }

    /// The surface type `method` is called on: the iterator the declaration of `object` yields (`Iterator<&int>` for
    /// `xs.iter().filter(p)`), or `inferred`, its own type. Inference stands a `Vec` of the items in for an iterator, so the
    /// declarations are followed through every link that yields one, down to the collection it starts from.
    fn declared_iterated_type(
        &self,
        object: &Expression,
        inferred: &Type,
        method: &str,
    ) -> Option<Type> {
        let surface = self.core_surface();
        let Expression::MethodCall {
            object: source,
            method: link,
            ..
        } = object
        else {
            return self.iterated_binding_type(inferred, method);
        };
        let Some(source_type) = self
            .infer_expression_type(source)
            .filter(|t| surface.yields_iterator(t, link))
        else {
            return self.iterated_binding_type(inferred, method);
        };
        let source_type = self.declared_iterated_type(source, &source_type, link)?;
        let iterated = surface.method_signature(&source_type, link, &[])?.ret?;
        match iterated {
            // `cloned` / `copied`: the items are values of their own
            Type::Parameterized(name, items) if surface.adapter_clones_item(link) => {
                let own = items
                    .into_iter()
                    .map(|t| match t {
                        Type::Reference(value) => *value,
                        other => other,
                    })
                    .collect();
                Some(Type::Parameterized(name, own))
            }
            other => Some(other),
        }
    }

    /// A value `method` is called on where it stands: a collection that declares the method, or is iterated by reference
    /// for it (`xs.find(p)` is `xs.iter().find(p)`). `None` for a name bound to an iterator (`let mut it = text.chars()`,
    /// then `it.next()`): its inferred type does not show whether the items are references.
    fn iterated_binding_type(&self, inferred: &Type, method: &str) -> Option<Type> {
        let surface = self.core_surface();
        let of_references =
            matches!(inferred, Type::Vec(item) if matches!(&**item, Type::Reference(_)));
        let iterated = surface.is_adapter_on_type(inferred, method)
            && (surface.yields_iterator(inferred, method)
                || super::idiom_lowering::needs_iter_prefix(Some(inferred), method, ""));
        (!of_references && (surface.declares_itself(inferred, method) || iterated))
            .then(|| inferred.clone())
    }
}
