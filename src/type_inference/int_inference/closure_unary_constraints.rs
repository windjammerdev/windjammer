// Integer-width constraints for unary operators and closure bodies.

impl IntInference {
    pub(crate) fn collect_unary_or_closure_constraints<'ast>(
        &mut self,
        expr: &Expression<'ast>,
        return_type: Option<&Type>,
    ) {
        match expr {
            // `&v`, `&mut v`, `*r`, `-x`, `!x` have the width of their operand (references are transparent
            // to integer width), so a call `f(&v)` with `f(v: &Vec<i64>)` reaches `v`: `int_class_expr`
            // puts the unary in its operand's class, so the two share one id.
            Expression::Unary { operand, .. } => {
                self.collect_expression_constraints(operand, return_type)
            }
            Expression::Closure {
                parameters, body, ..
            } => self.collect_closure_constraints(parameters, body, &[]),
            _ => {}
        }
    }

    /// The callee of a call: an immediately-invoked closure sees its arguments, anything else is ordinary code.
    pub(crate) fn collect_callee_constraints<'ast>(
        &mut self,
        function: &Expression<'ast>,
        arguments: &[(Option<String>, &'ast Expression<'ast>)],
        return_type: Option<&Type>,
    ) {
        if let Expression::Closure { parameters, body, .. } = function {
            let arg_ids: Vec<ExprId> = arguments.iter().map(|(_, a)| self.get_expr_id(a)).collect();
            self.collect_closure_constraints(parameters, body, &arg_ids);
        } else {
            self.collect_expression_constraints(function, return_type);
        }
    }

    pub(crate) fn collect_closure_constraints<'ast>(
        &mut self,
        parameters: &[String],
        body: &Expression<'ast>,
        // Immediately-invoked closure (`(|v| v * 2)(x)`, the lowering of `x |> (|v| v * 2)`): an untyped
        // parameter is bound to its argument, so the body's literals take the argument's width.
        args: &[ExprId],
    ) {
                // A closure body is ordinary code: its literals follow the captured locals they meet
                // (`|| base * 2` with `base: int`). Parameters shadow outer names for the duration.
                let mut saved: Vec<(String, Option<ExprId>, Option<Type>)> = Vec::new();
                for (i, p) in parameters.iter().enumerate() {
                    let (name, ty) = match p.split_once(':') {
                        // `|edit w: Vec<int>|` is `w: &mut Vec<int>` in the text: a reference is transparent to integer width
                        Some((n, t)) => {
                            let t = t.trim();
                            let t = t.strip_prefix("&mut ").or_else(|| t.strip_prefix('&')).unwrap_or(t).trim();
                            (n.trim().to_string(), Some(self.parse_type_from_string(t)))
                        }
                        None => (p.trim().to_string(), None),
                    };
                    saved.push((
                        name.clone(),
                        self.var_assignments.remove(&name),
                        match ty {
                            Some(t) => self.var_types.insert(name.clone(), t),
                            None => self.var_types.remove(&name),
                        },
                    ));
                    if let Some(&arg) = args.get(i) {
                        self.var_assignments.insert(name, arg);
                    }
                }
                self.collect_expression_constraints(body, None);
                for (name, assignment, ty) in saved {
                    match assignment {
                        Some(a) => self.var_assignments.insert(name.clone(), a),
                        None => self.var_assignments.remove(&name),
                    };
                    match ty {
                        Some(t) => self.var_types.insert(name, t),
                        None => self.var_types.remove(&name),
                    };
                }

    }
}
