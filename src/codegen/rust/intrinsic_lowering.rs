//! Rust lowering of language intrinsics (ADR-0014 Phase 1) that need more than the
//! generic macro conversion: messages for `panic`/`todo`/`unreachable`/`assert_eq`,
//! `assert` with interpolated messages, `debug(x)`, and brace-safe literal printing.
//!
//! Name knowledge comes from `crate::intrinsics::Intrinsic`; both the plain-call and
//! the deprecated `name!(..)` spellings arrive here as the same `Call` node.

use crate::intrinsics::Intrinsic;
use crate::parser::{Expression, Literal, Type};

use super::CodeGenerator;

/// Standard-library functions a `use` brings into scope by name: `use std::log::debug`,
/// `use std::log::{debug, info}` and `use std::log::*` (every intrinsic-named function the module exports).
pub(super) fn std_fn_names_imported_by(path: &[String], out: &mut std::collections::HashSet<String>) {
    let exports = |module: &str, name: &str| super::runtime_signatures::runtime_signature(&format!("{module}::{name}")).is_some();
    let joined = path.join("::");
    let Some(rest) = joined.strip_prefix("std::") else { return };
    if let Some((module, names)) = super::program_generation::parse_braced_use_segment(rest) {
        out.extend(names.into_iter().filter(|n| exports(module, n)).map(str::to_string));
    } else if let Some(module) = rest.strip_suffix("::*") {
        out.extend(Intrinsic::ALL.iter().map(|i| i.call_name()).filter(|n| exports(module, n)).map(str::to_string));
    } else if let Some((module, name)) = rest.rsplit_once("::") {
        if exports(module, name) {
            out.insert(name.to_string());
        }
    }
}

/// The template and arguments of a `format` node: what the parser makes of `"${x}"` and of the `format!(..)` spelling.
/// The registry says which built-in the node is; `None` for every other expression.
pub(super) fn format_node_args<'a, 'ast>(
    expr: &'a Expression<'ast>,
) -> Option<&'a [&'ast Expression<'ast>]> {
    match expr {
        Expression::MacroInvocation { name, args, .. }
            if Intrinsic::from_macro_name(name) == Some(Intrinsic::Format) =>
        {
            Some(args)
        }
        _ => None,
    }
}

/// The name of the print intrinsic a call names (`println`), `None` for any other call.
pub(super) fn print_intrinsic_name(func_name: &str) -> Option<&'static str> {
    Intrinsic::from_call_name(func_name)
        .filter(|i| i.is_print())
        .map(|i| i.call_name())
}

/// A name every program has without an import that is a macro of Rust's std (`unimplemented`): the prelude and std's own
/// table say both, whether or not the intrinsics registry has an entry for it.
fn is_prelude_rust_macro(name: &str) -> bool {
    use crate::stdlib_surface::std_modules::{kind, lookup};
    crate::resolve::is_prelude_value(name)
        && lookup(name).is_some_and(|k| k & kind::RUST_MACRO != 0)
}

/// Whether `expr` is a call (or macro invocation) of a registry intrinsic that declares `()` or never returns
/// (`println`, `assert_eq`, `panic`): the registry, not the call's name, says so.
pub(super) fn expression_is_unit_or_diverging_intrinsic(expr: &Expression) -> bool {
    let intrinsic = match expr {
        Expression::Call { function, .. } => match &**function {
            Expression::Identifier { name, .. } => Intrinsic::from_call_name(name),
            _ => None,
        },
        Expression::MacroInvocation { name, .. } => Intrinsic::from_macro_name(name),
        _ => None,
    };
    intrinsic.is_some_and(|i| i.returns_unit() || i.diverges())
}

/// Double the braces that are text of a Rust string literal; those of a `\u{..}` escape belong to the escape.
fn escape_format_braces(rust_literal: &str) -> String {
    let mut out = String::with_capacity(rust_literal.len());
    let mut chars = rust_literal.chars();
    while let Some(c) = chars.next() {
        out.push(c);
        match c {
            '{' | '}' => out.push(c),
            '\\' => {
                let escaped = chars.next();
                out.extend(escaped);
                if escaped == Some('u') {
                    for c in chars.by_ref() {
                        out.push(c);
                        if c == '}' {
                            break;
                        }
                    }
                }
            }
            _ => {}
        }
    }
    out
}

impl<'ast> CodeGenerator<'ast> {
    /// A call of a built-in that is a Rust macro and has no lowering of its own above (`assert(..)`, `format(..)`, `todo()`).
    pub(in crate::codegen::rust) fn try_generate_test_macro(
        &mut self,
        func_name: &str,
        arguments: &[(Option<String>, &Expression<'ast>)],
    ) -> Option<String> {
        // The caller resolved the name: nothing in the program has it. The prints are `try_generate_print_macro`'s.
        let intrinsic = Intrinsic::from_macro_name(func_name).filter(|i| !i.is_print());
        if intrinsic.is_none() && !is_prelude_rust_macro(func_name) {
            return None;
        }

        // Rust 2021: panic!(format!("...", args)) is invalid because
        // panic! requires a string literal as first arg.
        // Unwrap: panic(format!("...", a, b)) → panic!("...", a, b)
        if let (Some(Intrinsic::Panic), [(_, only)]) = (intrinsic, arguments) {
            if let Some(inner_args) = format_node_args(only) {
                let mut inner: Vec<String> = Vec::with_capacity(inner_args.len());
                if let [template, rest @ ..] = inner_args {
                    inner.push(self.format_macro_template_arg(template));
                    inner.extend(rest.iter().map(|a| self.generate_expression(a)));
                }
                return Some(format!("panic!({})", inner.join(", ")));
            }
        }

        // Rust `assert!` requires a string literal format template; variable messages need `"{}", msg`.
        if intrinsic == Some(Intrinsic::Assert) {
            return Some(self.emit_assert_macro(arguments));
        }

        let compares = matches!(intrinsic, Some(Intrinsic::AssertEq | Intrinsic::AssertNe));
        let args: Vec<String> = if intrinsic == Some(Intrinsic::Format) && !arguments.is_empty() {
            let mut out = Vec::with_capacity(arguments.len());
            out.push(self.format_macro_template_arg(arguments[0].1));
            for (_label, arg) in arguments.iter().skip(1) {
                out.push(self.generate_expression(arg));
            }
            out
        } else {
            let deref_operand = compares
                .then(|| self.borrowed_assert_operand(arguments))
                .flatten();
            arguments
                .iter()
                .enumerate()
                .map(|(i, (_label, arg))| {
                    let generated = self.generate_expression(arg);
                    if deref_operand == Some(i) {
                        return format!("*{generated}");
                    }
                    // Deref borrowed Copy params in assert_eq!/assert_ne!
                    // to avoid E0277 (&i32 != i32 for PartialEq)
                    if compares {
                        if let Expression::Identifier { name, .. } = arg {
                            if self.inferred_borrowed_params.contains(name.as_str()) {
                                let param_type = self
                                    .current_function_params
                                    .iter()
                                    .find(|p| p.name == *name)
                                    .map(|p| &p.type_);
                                let is_copy_ref = param_type.is_some_and(|t| {
                                    matches!(t, crate::parser::Type::Reference(inner)
                                        if self.is_type_copy(inner))
                                });
                                if is_copy_ref {
                                    return format!("*{}", generated);
                                }
                            }
                        }
                        // `assert_eq!` borrows both operands itself, so an element place is passed as
                        // the place: a borrow added to `make()[0]` would compare `&Vec` with `Vec`.
                        if matches!(arg, Expression::Index { .. })
                            && generated.starts_with('&')
                            && !generated.starts_with("&mut ")
                        {
                            return generated[1..].to_string();
                        }
                    }
                    generated
                })
                .collect()
        };
        Some(format!("{}!({})", func_name, args.join(", ")))
    }

    /// Lowering for registry intrinsics. `None` falls through to the generic path.
    pub(in crate::codegen::rust) fn try_generate_intrinsic_call(
        &mut self,
        func_name: &str,
        arguments: &[(Option<String>, &Expression<'ast>)],
    ) -> Option<String> {
        let intr = Intrinsic::from_call_name(func_name)?;
        let user_defined = self
            .signature_registry
            .get_signature(func_name)
            .map(|sig| !sig.is_extern)
            .unwrap_or(false);
        if user_defined || self.idiom.imported_std_fn_names.contains(func_name) {
            return None;
        }

        match intr {
            Intrinsic::Print | Intrinsic::Println | Intrinsic::Eprint | Intrinsic::Eprintln => {
                self.lower_literal_print(intr, arguments)
            }
            Intrinsic::Panic | Intrinsic::Todo | Intrinsic::Unreachable => {
                let macro_name = intr.call_name();
                if arguments.is_empty() {
                    return Some(format!("{macro_name}!()"));
                }
                if arguments.len() > 1 && matches!(arguments[0].1, Expression::Literal { value: Literal::String(_), .. }) {
                    // `panic("bad {}: {}", a, b)`: a template and its arguments, exactly as `println` takes them
                    let mut parts = vec![self.format_macro_template_arg(arguments[0].1)];
                    parts.extend(arguments[1..].iter().map(|(_, a)| self.generate_expression(a)));
                    return Some(format!("{macro_name}!({})", parts.join(", ")));
                }
                let msg = self.intrinsic_message_parts(arguments[0].1);
                Some(format!("{macro_name}!({msg})"))
            }
            Intrinsic::AssertEq | Intrinsic::AssertNe if arguments.len() >= 3 => {
                let a = self.generate_expression(arguments[0].1);
                let b = self.generate_expression(arguments[1].1);
                let msg = self.intrinsic_message_parts(arguments[2].1);
                Some(format!("{}!({a}, {b}, {msg})", intr.call_name()))
            }
            Intrinsic::Assert
                if arguments.len() >= 2 && format_node_args(arguments[1].1).is_some() =>
            {
                let cond = self.generate_expression(arguments[0].1);
                let msg = self.intrinsic_message_parts(arguments[1].1);
                Some(format!("assert!({cond}, {msg})"))
            }
            Intrinsic::Debug if arguments.len() == 1 => Some(self.lower_debug(arguments[0].1)),
            _ => None,
        }
    }

    /// Whether `expr` makes new text, calls of the built-in `format` included.
    pub(super) fn produces_text(&self, expr: &Expression) -> bool {
        super::string_analysis::expression_produces_string(expr) || self.calls_builtin_format(expr)
    }

    /// Whether `expr` calls the built-in `format`, which gives text. A function of the program with that name, or a
    /// closure held in a local or a parameter, is the one called, and its declaration says what it returns.
    pub(in crate::codegen::rust) fn calls_builtin_format(&self, expr: &Expression) -> bool {
        let Expression::Call {
            function: Expression::Identifier { name, .. },
            ..
        } = expr
        else {
            return false;
        };
        Intrinsic::from_macro_name(name) == Some(Intrinsic::Format)
            && !self.names_local_value(name)
            && self.get_signature_with_global(name).is_none()
    }

    /// `println("a { b")` (a literal with braces and no arguments) must print the braces
    /// verbatim: Rust's `println!` would otherwise parse them as placeholders.
    fn lower_literal_print(
        &mut self,
        intr: Intrinsic,
        arguments: &[(Option<String>, &Expression<'ast>)],
    ) -> Option<String> {
        if arguments.len() != 1 || self.should_use_runtime_io() {
            return None;
        }
        let Expression::Literal {
            value: value @ Literal::String(s),
            ..
        } = arguments[0].1
        else {
            return None;
        };
        if !s.contains('{') && !s.contains('}') {
            return None;
        }
        let lit = escape_format_braces(&self.generate_literal(value));
        Some(format!("{}!({lit})", intr.call_name()))
    }

    /// `template, args..` pieces for a Rust formatting macro from a message expression.
    fn intrinsic_message_parts(&mut self, msg: &Expression<'ast>) -> String {
        if let Some([template, args @ ..]) = format_node_args(msg) {
            let mut parts = vec![self.format_macro_template_arg(template)];
            parts.extend(args.iter().map(|a| self.generate_expression(a)));
            return parts.join(", ");
        }
        match msg {
            Expression::Literal {
                value: value @ Literal::String(_),
                ..
            } => escape_format_braces(&self.generate_literal(value)),
            other => format!("\"{{}}\", {}", self.generate_expression(other)),
        }
    }

    /// `debug(x)`: print `[file:line:col] x = value` to stderr and return `x`.
    /// Place expressions are cloned unless known `Copy`, so the user's value is never moved.
    fn lower_debug(&mut self, arg: &Expression<'ast>) -> String {
        let inner = self.generate_expression(arg);
        let is_place = matches!(
            arg,
            Expression::Identifier { .. }
                | Expression::FieldAccess { .. }
                | Expression::Index { .. }
        );
        if is_place {
            let known_copy = self
                .infer_expression_type(arg)
                // `[1, 2, 3]` infers as a fixed array but lowers to a growable `Vec`.
                .is_some_and(|t| !matches!(t, Type::Array(..)) && self.is_type_copy(&t));
            if !known_copy {
                let shown = inner.replace('\\', "\\\\").replace('"', "\\\"");
                return format!(
                    "{{ let __wj_dbg = {inner}.clone(); eprintln!(\"[{{}}:{{}}:{{}}] {{}} = {{:#?}}\", file!(), line!(), column!(), \"{shown}\", &__wj_dbg); __wj_dbg }}"
                );
            }
        }
        format!("dbg!({inner})")
    }
}
