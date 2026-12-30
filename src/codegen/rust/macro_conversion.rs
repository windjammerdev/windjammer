//! Macro conversion helpers for expression generation
//!
//! Handles conversion of Windjammer function calls to Rust macros:
//! - Test macros (assert, assert_eq, panic, etc.)
//! - Test runtime functions (assert_gt, assert_contains, etc.)
//! - Print macros (print, println, eprintln, eprint)
//!
//! Philosophy: Windjammer code uses function-call syntax for ergonomics,
//! but the compiler converts them to Rust macros when appropriate.

use crate::parser::{BinaryOp, Expression, Literal};

use super::intrinsic_lowering::{format_node_args, print_intrinsic_name};
use super::stdlib_method_traits::{classify_wj_std_import, WjStdImportKind};
use super::{string_analysis, CodeGenerator};

impl<'ast> CodeGenerator<'ast> {
    /// `assert_eq(first, wanted)` with `first: &String` and `wanted: String` (or any `&T` beside an owned `T`):
    /// Rust has no `&T == T`, so the borrowed operand is compared through its referent. Index of that operand.
    pub(super) fn borrowed_assert_operand(
        &self,
        arguments: &[(Option<String>, &Expression<'ast>)],
    ) -> Option<usize> {
        let [(_, left), (_, right)] = arguments else {
            return None;
        };
        let (l, r) = (
            self.infer_expression_type(left)?,
            self.infer_expression_type(right)?,
        );
        let borrowed = |t: &crate::parser::Type| matches!(t, crate::parser::Type::Reference(_));
        let (pl, pr) = (
            crate::codegen::rust::collection_detection::peel_type_reference(&l),
            crate::codegen::rust::collection_detection::peel_type_reference(&r),
        );
        let both_text = crate::codegen::rust::types::is_windjammer_text_type(pl)
            && crate::codegen::rust::types::is_windjammer_text_type(pr);
        if pl != pr && !both_text {
            return None;
        }
        match (borrowed(&l), borrowed(&r)) {
            (true, false) => Some(0),
            (false, true) => Some(1),
            _ => None,
        }
    }

    /// Lower Windjammer `assert(cond)` / `assert(cond, msg)` to Rust `assert!`.
    pub(in crate::codegen::rust) fn emit_assert_macro(
        &mut self,
        arguments: &[(Option<String>, &Expression<'ast>)],
    ) -> String {
        use crate::codegen::rust::call_site_borrow::expression_is_string_literal;

        let cond = self.generate_expression(arguments[0].1);
        if arguments.len() == 1 {
            return format!("assert!({})", cond);
        }

        let msg_expr = arguments[1].1;
        if expression_is_string_literal(msg_expr) {
            let msg = self.format_macro_template_arg(msg_expr);
            let rest: Vec<String> = arguments
                .iter()
                .skip(2)
                .map(|(_, arg)| self.generate_expression(arg))
                .collect();
            if rest.is_empty() {
                format!("assert!({}, {})", cond, msg)
            } else {
                format!("assert!({}, {}, {})", cond, msg, rest.join(", "))
            }
        } else {
            let msg = self.generate_expression(msg_expr);
            format!("assert!({}, \"{{}}\", {})", cond, msg)
        }
    }

    /// Try to qualify test assertion runtime functions
    /// Returns Some(code) if this is a test runtime function, None otherwise
    pub(in crate::codegen::rust) fn try_qualify_test_function(
        &mut self,
        func_name: &str,
        arguments: &[(Option<String>, &Expression<'ast>)],
    ) -> Option<String> {
        // Test runtime functions that need windjammer_runtime::test:: qualification
        if !crate::stdlib_surface::test_asserts::is_runtime_function(func_name) {
            return None;
        }

        // The string/collection assertions only look at their first argument: borrow it, so the caller keeps it.
        let borrows_first = crate::stdlib_surface::test_asserts::borrows_first_argument(func_name);
        let args: Vec<String> = arguments
            .iter()
            .enumerate()
            .map(|(idx, (_label, arg))| {
                let generated = self.generate_expression(arg);
                if borrows_first && idx == 0 && !generated.starts_with('&') {
                    format!("&{generated}")
                } else {
                    generated
                }
            })
            .collect();
        Some(format!(
            "windjammer_runtime::test::{}({})",
            func_name,
            args.join(", ")
        ))
    }

    /// Use windjammer_runtime::io for print builtins when this unit already links
    /// the runtime (`use std::http`, `use std::io`, …). Rust-std passthrough imports
    /// (`use std::collections::HashMap`, `use std::process`) must keep `println!`
    /// so `--no-cargo` rustc snippets compile without the runtime crate.
    pub(in crate::codegen::rust) fn should_use_runtime_io(&self) -> bool {
        self.runtime_std_module_imports
            .iter()
            .any(|m| matches!(classify_wj_std_import(m), WjStdImportKind::Runtime { .. }))
    }

    fn emit_runtime_print_call(
        io_fn: &str,
        format_literal: &str,
        format_args: &[String],
    ) -> String {
        if format_args.is_empty() {
            format!("{io_fn}({format_literal})")
        } else {
            format!(
                "{io_fn}(&format!({}{}))",
                format_literal,
                format!(", {}", format_args.join(", "))
            )
        }
    }

    /// Convert print/println/eprintln/eprint to windjammer_runtime::io calls.
    /// Returns Some(code) if this is a print function, None otherwise
    pub(in crate::codegen::rust) fn try_generate_print_macro(
        &mut self,
        func_name: &str,
        arguments: &[(Option<String>, &Expression<'ast>)],
    ) -> Option<String> {
        let print = print_intrinsic_name(func_name)?;
        // The arguments of a print are values (`${if c { a } else { b }}`): branch tails produce the
        // value instead of being statements ending in `;`.
        let prev_ctx = std::mem::replace(&mut self.in_expression_context, true);
        let out = self.try_generate_print_macro_inner(print, arguments);
        self.in_expression_context = prev_ctx;
        out
    }

    fn try_generate_print_macro_inner(
        &mut self,
        print: &str,
        arguments: &[(Option<String>, &Expression<'ast>)],
    ) -> Option<String> {
        if !self.should_use_runtime_io() {
            return self.try_generate_print_rust_macro(print, arguments);
        }

        // The runtime's io module has one function per print intrinsic, under the intrinsic's own name.
        let io_fn = &format!("windjammer_runtime::io::{print}");

        // Check if the first argument is a format! macro (from string interpolation)
        if let Some((_, first_arg)) = arguments.first() {
            if let Some([template, macro_args @ ..]) = format_node_args(first_arg) {
                let format_str = self.format_macro_template_arg(template);
                let format_args: Vec<String> = macro_args
                    .iter()
                    .map(|arg| self.generate_expression(arg))
                    .collect();
                return Some(Self::emit_runtime_print_call(
                    io_fn,
                    &format_str,
                    &format_args,
                ));
            }

            // Check for Binary expression with string concatenation (will become format!)
            if let Expression::Binary {
                left,
                op: BinaryOp::Add,
                right,
                ..
            } = **first_arg
            {
                // Check if this is string concatenation
                let has_string_literal = matches!(
                    left,
                    Expression::Literal {
                        value: Literal::String(_),
                        ..
                    }
                ) || matches!(
                    right,
                    Expression::Literal {
                        value: Literal::String(_),
                        ..
                    }
                ) || string_analysis::contains_string_literal(left)
                    || string_analysis::contains_string_literal(right);

                if has_string_literal {
                    let mut parts = Vec::new();
                    string_analysis::collect_concat_parts_static(left, &mut parts);
                    string_analysis::collect_concat_parts_static(right, &mut parts);

                    let format_str = format!("\"{}\"", "{}".repeat(parts.len()));
                    let format_args: Vec<String> = parts
                        .iter()
                        .map(|expr| self.generate_expression(expr))
                        .collect();

                    return Some(Self::emit_runtime_print_call(
                        io_fn,
                        &format_str,
                        &format_args,
                    ));
                }
            }
        }

        let args: Vec<String> = arguments
            .iter()
            .map(|(_label, arg)| self.generate_expression(arg))
            .collect();

        let first_arg_is_string_literal = arguments
            .first()
            .map(|(_, arg)| {
                matches!(
                    arg,
                    Expression::Literal {
                        value: Literal::String(_),
                        ..
                    }
                )
            })
            .unwrap_or(false);

        if args.is_empty() {
            return Some(format!("{io_fn}(\"\")"));
        }

        if args.len() == 1 && first_arg_is_string_literal {
            // Single string literal — pass directly as &str
            Some(format!("{io_fn}({})", args[0]))
        } else if args.len() == 1 && !first_arg_is_string_literal {
            // Single non-string value — format it
            Some(Self::emit_runtime_print_call(io_fn, "\"{}\"", &args))
        } else if first_arg_is_string_literal {
            // println("fmt {}", a, b) — first arg is format template
            Some(Self::emit_runtime_print_call(io_fn, &args[0], &args[1..]))
        } else {
            // Multiple non-literal args — join with spaces
            let format_str = format!("\"{}\"", " ".repeat(args.len()));
            Some(Self::emit_runtime_print_call(io_fn, &format_str, &args))
        }
    }

    /// Legacy Rust macro lowering for standalone builds without windjammer_runtime linked.
    fn try_generate_print_rust_macro(
        &mut self,
        func_name: &str,
        arguments: &[(Option<String>, &Expression<'ast>)],
    ) -> Option<String> {
        let target_macro = func_name;

        if let Some((_, first_arg)) = arguments.first() {
            if let Some([template, macro_args @ ..]) = format_node_args(first_arg) {
                let mut parts = vec![self.format_macro_template_arg(template)];
                parts.extend(macro_args.iter().map(|arg| self.generate_expression(arg)));
                return Some(format!("{}!({})", target_macro, parts.join(", ")));
            }

            if let Expression::Binary {
                left,
                op: BinaryOp::Add,
                right,
                ..
            } = **first_arg
            {
                let has_string_literal = matches!(
                    left,
                    Expression::Literal {
                        value: Literal::String(_),
                        ..
                    }
                ) || matches!(
                    right,
                    Expression::Literal {
                        value: Literal::String(_),
                        ..
                    }
                ) || string_analysis::contains_string_literal(left)
                    || string_analysis::contains_string_literal(right);

                if has_string_literal {
                    let mut parts = Vec::new();
                    string_analysis::collect_concat_parts_static(left, &mut parts);
                    string_analysis::collect_concat_parts_static(right, &mut parts);
                    let format_str = "{}".repeat(parts.len());
                    let format_args: Vec<String> = parts
                        .iter()
                        .map(|expr| self.generate_expression(expr))
                        .collect();
                    return Some(format!(
                        "{}!(\"{}\", {})",
                        target_macro,
                        format_str,
                        format_args.join(", ")
                    ));
                }
            }
        }

        let args: Vec<String> = arguments
            .iter()
            .map(|(_label, arg)| self.generate_expression(arg))
            .collect();

        let first_arg_is_string_literal = arguments
            .first()
            .map(|(_, arg)| {
                matches!(
                    arg,
                    Expression::Literal {
                        value: Literal::String(_),
                        ..
                    }
                )
            })
            .unwrap_or(false);

        if args.len() == 1 && !first_arg_is_string_literal {
            Some(format!("{}!(\"{{}}\", {})", target_macro, args[0]))
        } else {
            Some(format!("{}!({})", target_macro, args.join(", ")))
        }
    }
}
