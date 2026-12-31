//! A range index passed to a formal the callee declares as a list (`count(bytes[0..2])` with `count(bytes: Vec<u8>)`).
//!
//! `bytes[0..2]` lowers to a Rust slice, `[u8]`. A formal declared `Vec<T>` is emitted as `Vec<T>` or, when the
//! analyzer reads it as borrowed, `&Vec<T>`; a slice is neither, so the argument is copied into a list with
//! `.to_vec()` and borrowed when the emitted formal is a reference. The interpreter copies the range into a new list
//! too, so both engines pass the callee the same values. A formal declared `&[T]` or `&Vec<T>` is emitted as `&[T]`
//! and keeps the borrow of the range.
//!
//! The declared type comes from the WJ source formals codegen records for this program. After the post-emit refresh,
//! `formal_param_types` holds `Reference(declared)` for a borrowed formal, so it is read only as a fallback, where a
//! bare `Vec<T>` is still an owned list.

use crate::analyzer::{FunctionSignature, OwnershipMode};
use crate::codegen::rust::generator::CodeGenerator;
use crate::parser::{Expression, Type};

impl<'ast> CodeGenerator<'ast> {
    /// The argument text for a range index passed to a formal declared `Vec<T>`, or `None` when the rule does not
    /// apply (the argument is not a range index over a list, or the formal is not declared `Vec<T>`). `sig` is the
    /// callee signature `apply_ir_call_site_coercion` resolved for its borrow passthrough; this runs before that
    /// passthrough, since the range index arrives already borrowed (`&bytes[0..2]`).
    pub(super) fn range_slice_into_list_formal(
        &self,
        sig: &FunctionSignature,
        callee_name: &str,
        arg_index: usize,
        arg_expr: &Expression<'ast>,
        arg_str: &str,
        receiver_type_name: Option<&str>,
    ) -> Option<String> {
        // The parser lowers `xs[a..b]` to `xs.slice(a, b)` (`SLICE_SUGAR_METHOD`); `Index { Range }` is the unlowered form.
        let object = match arg_expr {
            Expression::MethodCall { object, .. } if self.expr_is_slice_sugar(arg_expr) => *object,
            Expression::Index {
                object,
                index: Expression::Range { .. },
                ..
            } => *object,
            _ => return None,
        };
        // `text[a..b]` is a text slice: text formals have their own coercion.
        if self
            .infer_expression_type(object)
            .as_ref()
            .is_some_and(crate::codegen::rust::types::is_windjammer_text_type)
        {
            return None;
        }
        // The range index usually arrives borrowed (`&bytes[0..2]`); `&mut` is a source write and is left alone.
        let text = arg_str.trim();
        if text.starts_with("&mut ") || text.ends_with(".to_vec()") {
            return None;
        }
        let slice = text.strip_prefix('&').unwrap_or(text).trim_start();
        let pidx = sig.arg_param_index(arg_index);
        // The declared type decides. After the post-emit refresh a borrowed `Vec<T>` formal reads `Reference(Vec)`, the
        // same as a declared `&[T]` before the refresh, so the WJ source declaration is read first.
        let declared = self
            .range_slice_declared_formal(callee_name, arg_index, receiver_type_name)
            .or_else(|| sig.formal_param_types.get(pidx).cloned())?;
        if !matches!(declared, Type::Vec(_)) {
            return None;
        }
        let ownership =
            crate::codegen::rust::call_signature_resolution::effective_param_ownership_for_arg(
                sig, arg_index,
            );
        let emitted_ref = sig
            .emitted_rust_ref_params
            .as_ref()
            .and_then(|flags| flags.get(pidx))
            .copied()
            == Some(true);
        let emitted = sig.param_types.get(pidx);
        let prefix = if matches!(ownership, OwnershipMode::MutBorrowed)
            || matches!(emitted, Some(Type::MutableReference(_)))
        {
            "&mut "
        } else if emitted_ref
            || matches!(ownership, OwnershipMode::Borrowed)
            || matches!(emitted, Some(Type::Reference(_)))
        {
            "&"
        } else {
            ""
        };
        Some(format!("{prefix}{slice}.to_vec()"))
    }

    /// The WJ source type of the callee's formal at `arg_index` (no `self` slot), when the callee is declared in this
    /// program: a method of `receiver_type_name`, else a free function.
    fn range_slice_declared_formal(
        &self,
        callee_name: &str,
        arg_index: usize,
        receiver_type_name: Option<&str>,
    ) -> Option<Type> {
        let simple = callee_name.rsplit("::").next().unwrap_or(callee_name);
        if let Some(rt) = receiver_type_name {
            return self
                .struct_method_ast_formal_param_types
                .get(rt)
                .and_then(|methods| methods.get(simple))
                .and_then(|formals| formals.get(arg_index))
                .cloned();
        }
        [callee_name, simple].into_iter().find_map(|key| {
            self.free_function_ast_formal_param_types
                .get(key)
                .and_then(|formals| formals.get(arg_index))
                .cloned()
        })
    }
}
