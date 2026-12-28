impl IntInference {
    fn extract_int_type(&self, ty: &Type) -> Option<IntType> {
        self.extract_nested_int_type(ty)
    }

    /// Extract int type from nested generics: Option<Vec<int>>, Vec<Option<int>>, etc.
    fn extract_nested_int_type(&self, ty: &Type) -> Option<IntType> {
        match ty {
            Type::Int32 => Some(IntType::I32),
            Type::Int => Some(IntType::I64),
            Type::Uint => Some(IntType::U64),
            Type::Custom(name) => match name.as_str() {
                "i32" => Some(IntType::I32),
                "i64" => Some(IntType::I64),
                "u32" => Some(IntType::U32),
                "u64" => Some(IntType::U64),
                "usize" => Some(IntType::Usize),
                "isize" => Some(IntType::Isize),
                "u8" => Some(IntType::U8),
                "i8" => Some(IntType::I8),
                "u16" => Some(IntType::U16),
                "i16" => Some(IntType::I16),
                _ => None,
            },
            Type::Tuple(types) => {
                for t in types {
                    if let Some(it) = self.extract_nested_int_type(t) {
                        return Some(it);
                    }
                }
                None
            }
            Type::Vec(inner) => self.extract_nested_int_type(inner),
            Type::Array(inner, _) => self.extract_nested_int_type(inner),
            Type::Parameterized(name, args)
                if crate::type_classification::is_single_elem_iterable_base(name)
                    && !args.is_empty() =>
            {
                self.extract_nested_int_type(&args[0])
            }
            Type::Parameterized(name, args)
                if crate::type_classification::is_map_type_name(name) && args.len() >= 2 =>
            {
                self.extract_nested_int_type(&args[1])
            }
            Type::Parameterized(..) => ty
                .parameterized_wrapper_payload()
                .and_then(|payload| self.extract_nested_int_type(payload)),
            Type::Reference(inner) | Type::MutableReference(inner) => {
                self.extract_nested_int_type(inner)
            }
            Type::Option(inner) => self.extract_nested_int_type(inner),
            Type::Result(ok, err) => self
                .extract_nested_int_type(ok)
                .or_else(|| self.extract_nested_int_type(err)),
            _ => None,
        }
    }

    /// The payload type `T` of an `Option<T>`, behind any references.
    fn extract_option_inner_type(&self, ty: &Type) -> Option<Type> {
        match ty {
            Type::Option(inner) => Some((**inner).clone()),
            Type::Reference(inner) | Type::MutableReference(inner) => {
                self.extract_option_inner_type(inner)
            }
            _ => None,
        }
    }

    /// Infer Type from an expression (for receiver type resolution in method calls)
    /// TDD: Enables HashMap<K,V>.insert and Vec<T>.push generic type propagation
    fn infer_type_from_expression<'ast>(&self, expr: &Expression<'ast>) -> Option<Type> {
        match expr {
            Expression::StructLiteral { name, .. } => Some(Type::Custom(name.clone())),
            Expression::Call { function, .. } => {
                let func_name = match function {
                    Expression::Identifier { name, .. } => Some(name.clone()),
                    Expression::FieldAccess { object, field, .. } => {
                        if let Expression::Identifier {
                            name: type_name, ..
                        } = object
                        {
                            Some(format!("{}::{}", type_name, field))
                        } else {
                            None
                        }
                    }
                    _ => None,
                };
                func_name.and_then(|name| {
                    self.function_signatures
                        .get(&name)
                        .and_then(|(_, ret)| ret.clone())
                })
            }
            Expression::MethodCall {
                object,
                method,
                arguments,
                ..
            } => self
                .resolve_method_signature(object, method, arguments.len(), None)
                .and_then(|(_, ret)| ret),
            Expression::Identifier { name, .. } => {
                if name == "self" {
                    self.current_impl_type
                        .as_ref()
                        .map(|s| Type::Custom(s.clone()))
                } else {
                    self.var_types
                        .get(name)
                        .or_else(|| self.const_types.get(&self.current_file_name, name))
                        .cloned()
                }
            }
            Expression::FieldAccess { object, field, .. } => {
                let object_type = self.infer_type_from_expression(object)?;
                let struct_name = match &object_type {
                    Type::Custom(name) => name.clone(),
                    _ => return None,
                };
                // TDD FIX: Strip generic params for struct field lookup
                // `ObjectPool<T>` → `ObjectPool`
                let base_name = if let Some(idx) = struct_name.find('<') {
                    &struct_name[..idx]
                } else {
                    &struct_name
                };
                let fields = if matches!(
                    *object,
                    Expression::Identifier { ref name, .. } if name == "self"
                ) {
                    self.current_impl_type
                        .as_deref()
                        .and_then(|ty| self.lookup_struct_fields_for_impl_type(ty))
                } else {
                    self.lookup_struct_fields(base_name)
                };
                fields.and_then(|m| m.get(field)).cloned()
            }
            Expression::Index { object, .. } => {
                let object_type = self.infer_type_from_expression(object)?;
                self.extract_vec_element_type(&object_type)
            }
            Expression::Cast { type_, .. } => Some(type_.clone()),
            Expression::Literal {
                value: crate::parser::Literal::Float(_),
                ..
            } => Some(Type::Float),
            Expression::Binary { left, op, .. } => {
                // TDD FIX: Binary operations return the type of their operands
                // For arithmetic (Add, Sub, Mul, Div, Mod): result type = operand type
                // For comparison (Eq, Lt, Gt, etc.): result type = bool
                use crate::parser::ast::operators::BinaryOp;
                match op {
                    BinaryOp::Add
                    | BinaryOp::Sub
                    | BinaryOp::Mul
                    | BinaryOp::Div
                    | BinaryOp::Mod
                    | BinaryOp::BitAnd
                    | BinaryOp::BitOr
                    | BinaryOp::BitXor
                    | BinaryOp::Shl
                    | BinaryOp::Shr => {
                        // Arithmetic: result has same type as operands
                        self.infer_type_from_expression(left)
                    }
                    BinaryOp::Eq
                    | BinaryOp::Ne
                    | BinaryOp::Lt
                    | BinaryOp::Le
                    | BinaryOp::Gt
                    | BinaryOp::Ge => {
                        // Comparison: result is bool
                        Some(Type::Bool)
                    }
                    BinaryOp::And | BinaryOp::Or => {
                        // Logical: result is bool
                        Some(Type::Bool)
                    }
                }
            }
            _ => None,
        }
    }

    /// Extract key type K from HashMap<K,V> or BTreeMap<K,V>
    fn extract_map_key_type(&self, ty: &Type) -> Option<Type> {
        match ty {
            Type::Parameterized(name, args) => {
                let base = crate::type_inference::generic_type_base_name(name);
                if crate::type_classification::is_map_type_name(base) && args.len() >= 2 {
                    Some(args[0].clone())
                } else {
                    None
                }
            }
            Type::Custom(name) if name.contains('<') => {
                let base = name.split('<').next().unwrap_or(name);
                if crate::type_classification::is_map_type_name(base) {
                    if let (Some(start), Some(end)) = (name.find('<'), name.rfind('>')) {
                        let inner = &name[start + 1..end];
                        let key = inner.split(',').next()?.trim();
                        return Some(self.parse_type_from_string(key));
                    }
                }
                None
            }
            Type::Reference(inner) | Type::MutableReference(inner) => {
                self.extract_map_key_type(inner)
            }
            _ => None,
        }
    }

    /// The element type `T` of a `Vec<T>`, behind any references.
    fn extract_vec_element_type(&self, ty: &Type) -> Option<Type> {
        match ty {
            Type::Vec(_) | Type::Parameterized(..) => ty.vec_element_type().cloned(),
            Type::Reference(inner) | Type::MutableReference(inner) => {
                self.extract_vec_element_type(inner)
            }
            _ => None,
        }
    }

    /// Resolve `(param_types, return_type)` for a method call from `function_signatures`,
    /// including generic substitution from the receiver type.
    fn resolve_method_signature<'ast>(
        &self,
        object: &Expression<'ast>,
        method: &str,
        arg_count: usize,
        context_type: Option<&Type>,
    ) -> Option<(Vec<Type>, Option<Type>)> {
        // Runtime-std free functions parsed as MethodCall: `strings.len(s)`.
        // Registry key is `strings::len`, not a receiver method — skip when `object`
        // is a local (e.g. `map.get(k)` must not resolve as `map::get`).
        if let Expression::Identifier { name, .. } = object {
            if !self.var_types.contains_key(name) && !self.const_types.is_declared(name) {
                let qualified = format!("{name}::{method}");
                if let Some((params, ret)) = self.function_signatures.get(&qualified).cloned() {
                    return Some((params, ret));
                }
            }
        }

        let inferred = self.infer_type_from_expression(object);
        if let Some(receiver) = &inferred {
            let declared = self
                .program_method_signature(receiver, method)
                .or_else(|| self.std_method_signature(receiver, method));
            if declared.is_some() {
                return declared;
            }
        }
        let receiver_type = inferred.or_else(|| context_type.cloned())?;
        // Bare `HashMap` (no type args yet) must still count as a map so we never
        // fall through to suffix lookup (Vec::insert → usize key).
        let receiver_is_map = self.extract_map_key_type(&receiver_type).is_some()
            || match &receiver_type {
                Type::Custom(n) => {
                    let base = n.split('<').next().unwrap_or(n);
                    crate::type_classification::is_map_type_name(base)
                }
                Type::Parameterized(base, _) => {
                    let b = crate::type_inference::generic_type_base_name(base);
                    crate::type_classification::is_map_type_name(b)
                }
                Type::Reference(inner) | Type::MutableReference(inner) => {
                    self.extract_map_key_type(inner).is_some()
                        || matches!(
                            inner.as_ref(),
                            Type::Custom(n) if {
                                let base = n.split('<').next().unwrap_or(n.as_str());
                                crate::type_classification::is_map_type_name(base)
                            }
                        )
                }
                _ => false,
            };
        let (qualified, receiver_generics) =
            self.qualified_method_key_and_generics(&receiver_type, method);

        let bind = |ty: &Type| self.substitute_generic_params_typed(ty, &receiver_generics);

        let registered = self
            .function_signatures
            .get(&qualified)
            .filter(|_| !self.is_program_type(&receiver_type));
        if let Some((params, ret)) = registered {
            return Some((params.iter().map(bind).collect(), ret.as_ref().map(bind)));
        }

        if receiver_is_map {
            return None;
        }

        // Suffix fallback: only when every homonym agrees. Picking "the first" of
        // `i8::min` / `u16::min` / ... depended on map iteration order (nondeterministic output).
        let mut candidates = self
            .function_signatures
            .iter()
            .filter(|(func_name, (params, _))| {
                // `ends_with` is necessary for the last segment to equal `method`; it spares building a
                // `split("::")` searcher for the (many) keys that cannot match.
                func_name.ends_with(method)
                    && func_name.split("::").last() == Some(method)
                    && (params.len() == arg_count + 1 || params.len() == arg_count)
                    && Self::key_may_be_method_of(func_name, params, arg_count, &receiver_type)
            })
            .map(|(_, sig)| sig);
        let first = candidates.next()?;
        if candidates.any(|other| other != first) {
            return None;
        }
        Some((first.0.iter().map(bind).collect(), first.1.clone()))
    }

    /// A suffix candidate `Owner::method` can be the method a receiver of type `receiver` calls only when `Owner` is
    /// that type (or the receiver is a type parameter, reached through a bound): `Panel::width(w: i32)` is not the
    /// `width` of a `RailItem`. A candidate with no type owner (`len`, `list::len`) is a free function: it is a
    /// method only when it declares the receiver as its first formal (`fn len<T>(xs: Vec<T>)` of a sequence), so
    /// `fn len(c: List)` is not the `len` of an `int`.
    fn key_may_be_method_of(func_name: &str, params: &[Type], arg_count: usize, receiver: &Type) -> bool {
        fn peel(t: &Type) -> &Type {
            match t {
                Type::Reference(inner) | Type::MutableReference(inner) => peel(inner),
                other => other,
            }
        }
        let owner = func_name.rsplit_once("::").map(|(path, _)| path.rsplit("::").next().unwrap_or(path));
        let owner_is_type = owner.is_some_and(|o| {
            o.chars().next().is_some_and(|c| c.is_ascii_uppercase()) || crate::type_classification::is_primitive_type_name(o)
        });
        if !owner_is_type {
            return params.len() == arg_count + 1 && crate::type_classification::first_formal_accepts_receiver(&params[0], receiver);
        }
        let owner = owner.unwrap_or_default();
        let receiver_name = match peel(receiver) {
            Type::Custom(n) | Type::Parameterized(n, _) => n.as_str(),
            _ => return true,
        };
        let leaf = receiver_name.split('<').next().unwrap_or(receiver_name);
        let leaf = leaf.rsplit("::").next().unwrap_or(leaf);
        let type_param = leaf.len() == 1 && leaf.chars().all(|c| c.is_ascii_uppercase());
        type_param || owner == leaf
    }

    /// The signature of `receiver.method(..)` as the program's `impl` declares it, bound to the receiver's type arguments
    /// by position: for `impl Pair<B, A>`, `B` is the first argument of the receiver's `Pair<u8, i64>`. `None` when the
    /// program declares no such method, or several under one name.
    fn program_method_signature(
        &self,
        receiver: &Type,
        method: &str,
    ) -> Option<(Vec<Type>, Option<Type>)> {
        let (owner, arguments) = self.type_name_and_arguments(receiver)?;
        let mut declared = self.function_signatures.program_methods(&owner, method);
        let (written, (params, ret)) = declared.next().filter(|_| declared.next().is_none())?;
        let parameters: Vec<String> = written
            .split_once('<')
            .and_then(|(_, names)| names.strip_suffix('>'))
            .map_or_else(Vec::new, |names| {
                names
                    .split(',')
                    .map(|name| name.trim().to_string())
                    .collect()
            });
        let bind = |ty: &Type| crate::typing::core_surface::substitute(ty, &parameters, &arguments);
        Some((params.iter().map(bind).collect(), ret.as_ref().map(bind)))
    }

    /// The signature of `receiver.method(..)` as `std/rust_core.wji` declares it, bound to the receiver's type
    /// arguments (`Vec<u8>` gives `get(usize) -> Option<u8>`, `u8` gives `min(u8) -> u8`). `None` when the receiver is
    /// a type of the program, or when std declares no such method on the type itself (a list also has the enumerable
    /// methods, whose results are declared in Windjammer's `int` and are `usize` when compiled: `index_of`).
    fn std_method_signature(
        &self,
        receiver: &Type,
        method: &str,
    ) -> Option<(Vec<Type>, Option<Type>)> {
        let std_type = crate::typing::core_surface::surface_type_name(receiver)?;
        if self.is_program_type(receiver) || !self.core_surface.has(std_type, method) {
            return None;
        }
        let sig = self.core_surface.method_signature(receiver, method, &[])?;
        Some((
            sig.params.iter().map(Self::without_references).collect(),
            sig.ret.as_ref().map(Self::without_references),
        ))
    }

    /// The program declares the type this receiver names, whatever std has under the same name.
    fn is_program_type(&self, receiver: &Type) -> bool {
        self.type_name_and_arguments(receiver)
            .is_some_and(|(owner, _)| self.lookup_struct_fields(&owner).is_some())
    }

    /// A type as integer widths see it: a reference has the width of what it refers to.
    fn without_references(ty: &Type) -> Type {
        let inner = |t: &Type| Box::new(Self::without_references(t));
        match ty {
            Type::Reference(t) | Type::MutableReference(t) => Self::without_references(t),
            Type::Option(t) => Type::Option(inner(t)),
            Type::Vec(t) => Type::Vec(inner(t)),
            Type::Result(ok, err) => Type::Result(inner(ok), inner(err)),
            Type::Tuple(types) => Type::Tuple(types.iter().map(Self::without_references).collect()),
            Type::Parameterized(name, args) => Type::Parameterized(
                name.clone(),
                args.iter().map(Self::without_references).collect(),
            ),
            _ => ty.clone(),
        }
    }

    /// The signature key of `receiver_type`'s `method` and the type arguments the receiver is written with.
    fn qualified_method_key_and_generics(
        &self,
        receiver_type: &Type,
        method: &str,
    ) -> (String, Vec<Type>) {
        self.type_name_and_arguments(receiver_type)
            .map_or_else(Default::default, |(owner, generics)| {
                (format!("{owner}::{method}"), generics)
            })
    }

    /// The name and the type arguments of a named type, behind any references: `Pair<u8, i64>` is `Pair` with
    /// `[u8, i64]`, `Vec<u8>` is `Vec` with `[u8]`. `None` for a type without a name (a number, a tuple).
    fn type_name_and_arguments(&self, ty: &Type) -> Option<(String, Vec<Type>)> {
        let arguments = match ty {
            Type::Reference(inner) | Type::MutableReference(inner) => {
                return self.type_name_and_arguments(inner)
            }
            Type::Parameterized(name, arguments) => return Some((name.clone(), arguments.clone())),
            Type::Custom(name) => {
                return Some(match name.split_once('<') {
                    Some((base, written)) => {
                        let written = written.strip_suffix('>').unwrap_or(written);
                        (
                            base.to_string(),
                            written
                                .split(',')
                                .map(|t| self.parse_type_from_string(t.trim()))
                                .collect(),
                        )
                    }
                    None => (name.clone(), Vec::new()),
                });
            }
            Type::Vec(element) => vec![(**element).clone()],
            Type::Option(payload) => vec![(**payload).clone()],
            Type::Result(ok, err) => vec![(**ok).clone(), (**err).clone()],
            _ => return None,
        };
        Some((
            crate::type_classification::type_to_registry_base(ty)?,
            arguments,
        ))
    }

    fn method_call_returns_usize<'ast>(&self, expr: &Expression<'ast>) -> bool {
        let Expression::MethodCall {
            object,
            method,
            arguments,
            ..
        } = expr
        else {
            return false;
        };
        self.resolve_method_signature(object, method, arguments.len(), None)
            .and_then(|(_, ret)| ret)
            .and_then(|ty| self.extract_int_type(&ty))
            .is_some_and(|t| t == IntType::Usize)
    }

    fn apply_method_param_int_constraints<'ast>(
        &mut self,
        param_types: &[Type],
        arguments: &[(Option<String>, &'ast Expression<'ast>)],
        method: &str,
        return_type: Option<&Type>,
    ) {
        let param_offset = if param_types.len() == arguments.len() + 1 {
            1
        } else {
            0
        };
        for (i, (_label, arg)) in arguments.iter().enumerate() {
            let param_type = param_types.get(i + param_offset);
            if let Some(param_type) = param_type {
                if let Some(int_ty) = self.extract_int_type(param_type) {
                    let arg_id = self.get_expr_id(arg);
                    self.constraints.push(IntConstraint::MustBe(
                        arg_id,
                        int_ty,
                        format!("{}() parameter {}", method, i),
                    ));
                }
            }
            // Prefer the formal's type over the enclosing function return (Vec<u8>
            // returns must not pollute push-arg nested bitops via nested extract).
            self.collect_expression_constraints(
                arg,
                param_type.or(return_type),
            );
        }
    }
}
