//! Std-method idioms an agent writes first: the call-site fixups that make them compile.

use crate::parser::*;

use super::callee::StdMethod;
use crate::codegen::rust::CodeGenerator;

impl<'ast> CodeGenerator<'ast> {
    /// Adjust receiver/argument text for `cmp(&x)`, `get(..).unwrap_or(0)`, `unwrap_or(&0)`,
    /// `lines().next().unwrap_or("0")` and direct iterator adapters on collections.
    pub(super) fn mc_fix_std_idiom_call(
        &mut self,
        callee: Option<&StdMethod>,
        object: &Expression<'ast>,
        method: &str,
        arguments: &[(Option<String>, &'ast Expression<'ast>)],
        obj_str: &mut String,
        args: &mut [String],
    ) -> Option<String> {
        if let Some(lowered) = self.mc_lower_text_option_copy(object, method, args, obj_str) {
            return Some(lowered);
        }
        if let Some(lowered) = self.mc_lower_ref_text_option_default(object, method, arguments, args, obj_str) {
            return Some(lowered);
        }
        // `map_err(|_| "literal")` into a `Result<_, string>`: the error is an owned `String`
        if arguments
            .iter()
            .any(|(_, a)| Self::is_closure_of_a_literal_text(a))
        {
            for i in self.arguments_giving_owned_text(callee, object, method, arguments) {
                if let (Some((_, given)), Some(arg)) = (arguments.get(i), args.get_mut(i)) {
                    if Self::is_closure_of_a_literal_text(given) && arg.ends_with('"') {
                        arg.push_str(".to_string()");
                    }
                }
            }
        }
        // `opt.unwrap_or(&0)`: a literal behind an explicit `&` is a reference default (`Option<&T>`
        // from `map.get(k)`); the by-value call-site rules must not strip it.
        if matches!(method, "cmp" | "partial_cmp" | "eq" | "ne" | "lt" | "le" | "gt" | "ge")
            && args.len() == 1
        {
            // The comparison methods take `&Self`: an explicit `&` is the argument, not a hint.
            if let Some((_, Expression::Unary { op: UnaryOp::Ref, .. })) = arguments.first() {
                if !args[0].starts_with('&') {
                    // D-CLONE-REDUNDANT: borrowing needs no copy (`&a.1`, not `&a.1.clone()`).
                    let place = args[0].strip_suffix(".clone()").unwrap_or(&args[0]).to_string();
                    args[0] = format!("&{place}");
                }
            }
        }
        // `map.get(k).unwrap_or(0)` (read the element by value) is lowered once, from the receiver's
        // `Option<&T>` type, in `idiom_lowering::lower_option_default_and_cmp`.
        // `opt.unwrap_or("lit")` on an `Option<&str>` (`lines().next()`, `split(..).next()`): the default
        // stays `&str`; coercing the literal to an owned `String` is a type error there.
        let literal_default = matches!(
            arguments,
            [(
                _,
                Expression::Literal { .. }
                    | Expression::Unary {
                        op: UnaryOp::Ref,
                        ..
                    }
            )]
        );
        if args.len() == 1 && literal_default && self.is_payload_default(object, method) {
            if let Some((_, Expression::Literal { value: Literal::String(_), .. })) = arguments.first() {
                let recv_is_str_ref = obj_str.contains(".lines()")
                    || obj_str.contains(".split_whitespace()")
                    || self.infer_expression_type(object).is_some_and(|t| {
                        matches!(&t, Type::Option(inner)
                            if matches!(&**inner, Type::Reference(i) if matches!(&**i, Type::Custom(n) if n == "str") || matches!(&**i, Type::String)))
                    })
                    || Self::receiver_is_text_iterator_next(self, object);
                if recv_is_str_ref {
                    // the default is the bare literal, not an owned copy of it
                    if let (Some(open), Some(close)) = (args[0].find('"'), args[0].rfind('"')) {
                        args[0] = args[0][open..=close].to_string();
                    }
                }
            }
            if let Some((_, Expression::Unary { op: UnaryOp::Ref, operand, .. })) = arguments.first() {
                if matches!(&**operand, Expression::Literal { .. }) && !args[0].starts_with('&') {
                    args[0] = format!("&{}", args[0]);
                }
            }
        }
        // `strings.chars(t).collect()`: the runtime returns the pieces as a `Vec`, which is
        // not an iterator; the interpreter's value is.
        if callee.is_some_and(|c| self.gathers_a_returned_collection(c, object)) {
            obj_str.push_str(".into_iter()");
        }
        let inferred_receiver_ty = self.infer_expression_type(object);
        // Direct iteration: `v.map(f)` / `v.filter(p)` on a collection is `v.iter().map(f)` in Rust
        // (`.iter()` is never written in Windjammer). Only names a Vec/slice/map/set does not define.
        if Self::is_direct_iterator_adapter(method)
            && !Self::receiver_text_is_iterator(obj_str)
            && (Self::is_collection_literal_expr(object)
                || inferred_receiver_ty.as_ref().is_some_and(Self::type_is_iterable_collection))
        {
            *obj_str = format!("{}.iter()", *obj_str);
        }
        None
    }

    /// Comparator and key closures (`sort_by(|a, b| ..)`) receive `&T`: while the closure is generated its
    /// parameters are references, so a map lookup keyed by one passes it as is (`totals.get(a)`).
    pub(super) fn mark_ref_closure_params(&mut self, method: &str, arg: &Expression<'ast>) -> Vec<String> {
        let Expression::Closure { parameters, .. } = arg else { return Vec::new() };
        if !matches!(method, "sort_by" | "sort_unstable_by" | "sort_by_key" | "sort_unstable_by_key" | "binary_search_by") {
            return Vec::new();
        }
        let names: Vec<String> = parameters.iter().map(|p| Self::closure_param_binding_name(p)).collect();
        names.into_iter().filter(|n| self.idiom.ref_closure_params.insert(n.clone())).collect()
    }

    /// A comparator parameter is already `&T`: passed as a call argument it stays as it is (`totals.get(a)`),
    /// whatever borrow the signature-driven stages put in front of it.
    pub(super) fn unborrow_ref_closure_args(&self, arguments: &[(Option<String>, &'ast Expression<'ast>)], mut args: Vec<String>) -> Vec<String> {
        for (arg, (_, expr)) in args.iter_mut().zip(arguments) {
            if matches!(expr, Expression::Identifier { name, .. } if self.idiom.ref_closure_params.contains(name.as_str())) {
                if let Some(rest) = arg.strip_prefix('&').filter(|r| !r.starts_with("mut ")) {
                    *arg = rest.to_string();
                }
            }
        }
        args
    }

    /// `text.contains(ch)`, `text.split(ch)`: a `char` given to a method of a text is the pattern itself, passed by
    /// value (`&char` is no pattern in Rust), whatever borrow a same-named list method (`Vec::contains(&T)`) asks for.
    /// A closure parameter that is a reference (`filter(|c| vowels.contains(c))`) is read through it.
    pub(super) fn pass_chars_to_text_by_value(
        &self,
        receiver: Option<&Type>,
        arguments: &[(Option<String>, &'ast Expression<'ast>)],
        args: &mut [String],
    ) {
        use super::reference_depth;
        if !receiver.is_some_and(|t| crate::codegen::rust::types::is_windjammer_text_type(reference_depth(t).1)) {
            return;
        }
        for (arg, (_, expr)) in args.iter_mut().zip(arguments) {
            let Some(ty) = self.infer_expression_type(expr) else { continue };
            let (depth, value) = reference_depth(&ty);
            if !matches!(value, Type::Custom(name) if name == "char") {
                continue;
            }
            let written_deref = matches!(expr, Expression::Unary { .. });
            let place = arg.trim_start_matches(|c| c == '&' || (c == '*' && !written_deref));
            *arg = format!("{}{place}", "*".repeat(depth));
        }
    }

    /// Undo the per-closure parameter marks: the borrowed-iterator names and the `&T` comparator names.
    pub(super) fn release_closure_param_marks(&mut self, borrowed: &[String], refs: &[String]) {
        borrowed.iter().for_each(|p| { self.borrowed_iterator_vars.remove(p); });
        refs.iter().for_each(|n| { self.idiom.ref_closure_params.remove(n); });
    }

    /// `text.split(..).next()` (also `nth`, `last`, through adapters): an `Option<&str>`.
    pub(in crate::codegen::rust) fn is_text_slice_option(expr: &Expression<'ast>) -> bool {
        fn splits(e: &Expression<'_>) -> bool {
            match e {
                Expression::MethodCall { object, method, .. } => {
                    matches!(
                        method.as_str(),
                        "split" | "rsplit" | "lines" | "split_whitespace" | "split_terminator" | "splitn" | "rsplitn"
                            | "split_ascii_whitespace"
                    ) || splits(object)
                }
                _ => false,
            }
        }
        matches!(expr, Expression::MethodCall { object, method, .. }
            if matches!(method.as_str(), "next" | "nth" | "last" | "next_back") && splits(object))
    }

    /// `.copied()` / `.cloned()` on an option of string slices (`s.split(" ").next()`, a local of type
    /// `Option<&str>`): a piece of text is already a value in Windjammer (the interpreter treats both as the
    /// identity) and Rust has no `Option<&str>::copied`.
    fn mc_lower_text_option_copy(
        &self,
        object: &Expression<'ast>,
        method: &str,
        args: &[String],
        obj_str: &str,
    ) -> Option<String> {
        if !matches!(method, "copied" | "cloned") || !args.is_empty() {
            return None;
        }
        let slice_option = matches!(self.infer_expression_type(object),
            Some(Type::Option(inner)) if matches!(inner.as_ref(), Type::Reference(p) if matches!(p.as_ref(), Type::Custom(n) if n == "str")));
        let known_slice = slice_option
            || self.receiver_is_text_iterator_next(object)
            || Self::is_text_slice_option(object)
            || matches!(object, Expression::Identifier { name, .. } if self.idiom.text_option_locals.contains(name));
        known_slice.then(|| obj_str.to_string())
    }

    fn is_closure_of_a_literal_text(e: &Expression<'_>) -> bool {
        matches!(
            e,
            Expression::Closure {
                body: Expression::Literal {
                    value: Literal::String(_),
                    ..
                },
                ..
            }
        )
    }

    /// The value behind a borrow, from the text of an argument printed for a `&T` parameter.
    pub(super) fn place_behind_borrow(printed: &str) -> &str {
        let mut place = printed.trim();
        while let Some(rest) = place.strip_prefix('&') {
            place = rest.trim_start();
        }
        place.strip_suffix(".to_string()").unwrap_or(place)
    }

    /// The owned copy of a borrowed view passed to an owned slot (`toks.push(s[i..j])` into `Vec<string>`), when the
    /// core surface declares the call a view: a text view (`&str`) is copied with `.to_string()`, a sequence result
    /// printed borrowed (`&v[a..b]`, a slice) with `.to_vec()`. `None` for anything else (it is cloned).
    pub(in crate::codegen::rust) fn owned_copy_of_view_arg(&self, arg: &Expression<'ast>, emitted: &str) -> Option<String> {
        let Expression::MethodCall { object, method, type_args, .. } = arg else { return None };
        let base = emitted.strip_prefix('&').filter(|b| !b.starts_with("mut "))?;
        let ret = self
            .infer_expression_type(object)
            .and_then(|recv| self.core_surface().method_signature(&recv, method, type_args.as_deref().unwrap_or(&[])))
            .and_then(|sig| sig.ret)?;
        match ret {
            Type::Reference(inner) if crate::codegen::rust::types::is_windjammer_text_type(&inner) => Some(format!("{base}.to_string()")),
            Type::Vec(_) => Some(format!("{base}.to_vec()")),
            _ => None,
        }
    }

    /// Is `object.method(a, b)` the range index `object[a..b]`? The parser lowers the range index to a two-argument call
    /// of `SLICE_SUGAR_METHOD`; a receiver whose own type declares a method of that name is calling that method.
    pub(in crate::codegen::rust) fn is_slice_sugar(&self, object: &Expression<'ast>, method: &str, argc: usize) -> bool {
        argc == 2 && method == crate::parser::SLICE_SUGAR_METHOD && {
            let receiver = self.mc_infer_method_receiver_type_name(object).or_else(|| self.infer_type_name(object));
            !self.receiver_defines_method(receiver.as_deref(), method)
        }
    }

    /// Is `expr` itself a range index (`x[a..b]`)?
    pub(in crate::codegen::rust) fn expr_is_slice_sugar(&self, expr: &Expression<'ast>) -> bool {
        matches!(expr, Expression::MethodCall { object, method, arguments, .. } if self.is_slice_sugar(object, method, arguments.len()))
    }

    /// `x[a..b]` (desugared to `.slice(a, b)`): bounds are `usize`, so bare non-negative literals and
    /// `as usize` for other integers.
    pub(super) fn mc_slice_expr(
        &self,
        obj_str: &str,
        args: &[String],
        arguments: &[(Option<String>, &'ast Expression<'ast>)],
    ) -> String {
        // Slice bounds are `usize`: bare non-negative literals, `as usize` for other integers.
        let mut bounds = args.to_vec();
        for (i, bound) in bounds.iter_mut().enumerate() {
            if let Some((_, arg_expr)) = arguments.get(i) {
                match arg_expr {
                    Expression::Literal { value: Literal::Int(n), .. } if *n >= 0 => {
                        *bound = n.to_string();
                    }
                    other => self.maybe_cast_index_to_usize(bound, other),
                }
            }
        }
        format!("&{}[{}..{}]", obj_str, bounds[0], bounds[1])
    }

    /// Iterator-only methods (no inherent `Vec`/slice/map/set method of the same name).
    pub(in crate::codegen::rust) fn is_direct_iterator_adapter(method: &str) -> bool {
        matches!(
            method,
            "map" | "filter" | "filter_map" | "flat_map" | "zip" | "take" | "skip" | "any" | "all"
                | "sum" | "product" | "count" | "fold" | "position" | "find" | "find_map"
                | "max_by_key" | "min_by_key" | "max_by" | "min_by" | "partition" | "unzip"
                | "chain" | "take_while" | "skip_while" | "for_each" | "step_by" | "rev"
                | "cloned" | "copied" | "flatten" | "inspect" | "scan" | "reduce"
        )
    }

    /// `it.next()` where `it` was bound to a `lines()` / `split(..)` / `split_whitespace()` iterator.
    pub(super) fn receiver_is_text_iterator_next(&self, object: &Expression<'ast>) -> bool {
        let Expression::MethodCall { object: inner, method, .. } = object else {
            return false;
        };
        let text_iterator_local = matches!(&**inner, Expression::Identifier { name, .. } if self.idiom.text_iterator_locals.contains(name));
        (text_iterator_local && self.hands_back_item(method)) || self.option_of_text_piece(object)
    }

    pub(super) fn receiver_text_is_iterator(obj_str: &str) -> bool {
        const ITER_SUFFIXES: &[&str] = &[
            ".iter()", ".iter_mut()", ".into_iter()", ".chars()", ".bytes()", ".lines()",
            ".keys()", ".values()", ".drain(..)", ".split_whitespace()",
        ];
        ITER_SUFFIXES.iter().any(|s| obj_str.ends_with(s))
            || (obj_str.ends_with(')')
                && [".map(", ".filter(", ".enumerate(", ".zip(", ".rev(", ".take(", ".skip(",
                    ".chain(", ".cloned(", ".copied(", ".filter_map(", ".flat_map(", ".peekable(",
                    ".take_while(", ".skip_while(", ".step_by(", ".windows(", ".chunks(", ".split("]
                    .iter()
                    .any(|m| obj_str.contains(m)))
    }

    pub(super) fn is_collection_literal_expr(object: &Expression<'_>) -> bool {
        matches!(object, Expression::Array { .. })
            || matches!(object, Expression::MacroInvocation { name, .. } if name == "vec")
    }

    pub(in crate::codegen::rust) fn type_is_iterable_collection(ty: &Type) -> bool {
        match ty {
            Type::Vec(_) | Type::Array(..) => true,
            Type::Reference(inner) | Type::MutableReference(inner) => Self::type_is_iterable_collection(inner),
            Type::Parameterized(name, _) | Type::Custom(name) => {
                let leaf = crate::type_classification::type_name_leaf(name);
                matches!(leaf, "Vec" | "VecDeque" | "HashSet" | "BTreeSet" | "HashMap" | "BTreeMap")
            }
            _ => false,
        }
    }

    /// `k` is an owned `String` local (`let k = "x"`), not yet a reference in the emitted Rust: an explicit
    /// `&k` collection-key argument must keep its `&` (`map.get(&k)`).
    pub(in crate::codegen::rust) fn is_owned_text_local(&self, operand: &Expression<'ast>) -> bool {
        let Expression::Identifier { name, .. } = operand else {
            return false;
        };
        let is_rust_ref = self.identifier_already_ref(name)
            || self.emitted_rust_ref_formals.contains(name.as_str())
            || self.str_ref_optimized_params.contains(name.as_str())
            || self.inferred_borrowed_params.contains(name.as_str())
            || self.borrowed_iterator_vars.contains(name);
        !is_rust_ref
            && self
                .local_var_types
                .get(name.as_str())
                .is_some_and(crate::codegen::rust::types::is_windjammer_text_type)
    }
}
