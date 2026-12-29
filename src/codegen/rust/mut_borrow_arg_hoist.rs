//! A call that borrows a place mutably for one argument (or for its `&mut self` receiver) while a later argument
//! uses the same place: `rand_point(rng, 6, rng.below(4) as f32)` is emitted as
//! `rand_point(&mut rng, 6_usize, rng.below(4_u64) as f32)`, which rustc refuses (E0499: the `&mut rng` borrow is
//! live while `rng.below` borrows it again). The later arguments are evaluated into temps first, in source order:
//! `{ let __wj_arg2 = rng.below(4_u64) as f32; rand_point(&mut rng, 6_usize, __wj_arg2) }`.
//!
//! Decisions are by place (a binding and its field path, `element_borrow_conflict::path_of`) and by the borrow the
//! call site solved for each argument, never by method or variable names. Disjoint places (`f(&mut a.x, a.y)`,
//! `f(&mut a, b.next())`) are left alone. Left-to-right evaluation is kept: every argument up to the last
//! conflicting one is hoisted, except literals, closures and borrows of places, which have no side effects.
//! A `&mut self` receiver uses Rust's two-phase borrow, so only a later argument that changes the receiver's place
//! (`v.push(v.pop())`) conflicts with it; a read (`v.push(v.len())`) compiles as written.

use crate::analyzer::task_structure::{block_mentions, children};
use crate::parser::{Expression, UnaryOp};

use super::element_borrow_conflict::{overlaps, path_of, written_path};
use super::CodeGenerator;

/// How a later argument has to touch a borrowed place to conflict with the borrow.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Touch {
    /// An explicit `&mut place` argument: any later use of the place conflicts.
    AnyUse,
    /// A two-phase `&mut self` receiver: only a later change of the place conflicts.
    Change,
}

/// A place the call borrows mutably: argument `index` (`None` for the receiver), the place, and what conflicts.
struct MutBorrow {
    index: Option<usize>,
    place: String,
    touch: Touch,
}

/// The place an expression denotes (`a.b`, or `v` for `v[i].x`), seen through `&`, `&mut` and `*`.
fn place_of(e: &Expression<'_>) -> Option<String> {
    match e {
        Expression::Unary {
            op: UnaryOp::Ref | UnaryOp::MutRef | UnaryOp::Deref,
            operand,
            ..
        } => place_of(operand),
        other => path_of(other).or_else(|| written_path(other)),
    }
}

/// The binding a place starts from (`a` of `a.b.c`).
fn place_root(place: &str) -> &str {
    place.split('.').next().unwrap_or(place)
}

impl<'ast> CodeGenerator<'ast> {
    /// Free-function call: hoist arguments after an argument emitted as a `&mut` borrow of a place that a later
    /// argument uses. Returns the `let` declarations to put before the call (empty when nothing conflicts).
    pub(in crate::codegen::rust) fn hoist_args_after_mut_place_borrow(
        &self,
        arguments: &[(Option<String>, &'ast Expression<'ast>)],
        args: &mut [String],
    ) -> String {
        let borrows = self.mut_place_borrowed_args(arguments, args);
        self.hoist_conflicting_args(arguments, args, &borrows)
    }

    /// Method call: as [`Self::hoist_args_after_mut_place_borrow`], plus the receiver when the method takes
    /// `&mut self` (by the IR's solved receiver, the resolved signature or the std surface's declaration).
    pub(in crate::codegen::rust) fn hoist_mut_place_args(
        &self,
        object: &Expression<'ast>,
        method: &str,
        sig: Option<&crate::analyzer::FunctionSignature>,
        arguments: &[(Option<String>, &'ast Expression<'ast>)],
        args: &mut [String],
    ) -> String {
        let mut borrows = self.mut_place_borrowed_args(arguments, args);
        let receiver_is_mut = sig.is_some_and(|s| {
            s.has_self_receiver
                && matches!(
                    s.param_ownership.first(),
                    Some(crate::analyzer::OwnershipMode::MutBorrowed)
                )
        }) || self.method_call_changes_receiver(object, method);
        if receiver_is_mut {
            if let Some(place) = place_of(object) {
                borrows.push(MutBorrow {
                    index: None,
                    place,
                    touch: Touch::Change,
                });
            }
        }
        self.hoist_conflicting_args(arguments, args, &borrows)
    }

    /// Arguments passed as a mutable borrow of a place: emitted `&mut place`, or a binding that already is a
    /// `&mut T` passed on as itself (an implicit reborrow).
    fn mut_place_borrowed_args(
        &self,
        arguments: &[(Option<String>, &'ast Expression<'ast>)],
        args: &[String],
    ) -> Vec<MutBorrow> {
        let mut out = Vec::new();
        for (i, ((_, arg), text)) in arguments.iter().zip(args.iter()).enumerate() {
            let emitted_mut_borrow = text.starts_with("&mut ");
            let mut_ref_binding = !text.starts_with('&')
                && matches!(arg, Expression::Identifier { name, .. } if self.identifier_already_mut_ref(name));
            if !emitted_mut_borrow && !mut_ref_binding {
                continue;
            }
            if let Some(place) = place_of(arg) {
                out.push(MutBorrow {
                    index: Some(i),
                    place,
                    touch: Touch::AnyUse,
                });
            }
        }
        out
    }

    fn hoist_conflicting_args(
        &self,
        arguments: &[(Option<String>, &'ast Expression<'ast>)],
        args: &mut [String],
        borrows: &[MutBorrow],
    ) -> String {
        let n = arguments.len().min(args.len());
        // The borrowed arguments stay in the call: hoisting `rng` of a `&mut Rng` binding would move the reference.
        let stay: Vec<bool> = arguments
            .iter()
            .zip(args.iter())
            .enumerate()
            .map(|(k, ((_, arg), text))| {
                borrows.iter().any(|b| b.index == Some(k))
                    || Self::argument_is_side_effect_free(arg, text)
            })
            .collect();
        let mut last_conflict: Option<usize> = None;
        for b in borrows {
            let first_later = b.index.map_or(0, |i| i + 1);
            for (j, (_, arg)) in arguments.iter().enumerate().take(n).skip(first_later) {
                // A later borrow of the same place cannot be fixed by evaluating it first.
                if !stay[j] && self.expression_touches_place(arg, &b.place, b.touch) {
                    last_conflict = Some(last_conflict.map_or(j, |l| l.max(j)));
                }
            }
        }
        let Some(last) = last_conflict else {
            return String::new();
        };
        let mut decls = String::new();
        for (k, text) in args.iter_mut().enumerate().take(last + 1) {
            if stay[k] {
                continue;
            }
            let temp = format!("__wj_arg{k}");
            decls.push_str(&format!("let {temp} = {text}; "));
            *text = temp;
        }
        decls
    }

    /// Evaluating the argument has no effect, so it can stay inside the call: a literal, a closure, or a borrow
    /// (or reborrow) of a place.
    fn argument_is_side_effect_free(arg: &Expression<'_>, text: &str) -> bool {
        match arg {
            Expression::Literal { .. } | Expression::Closure { .. } => true,
            Expression::Unary {
                op: UnaryOp::Ref | UnaryOp::MutRef,
                operand,
                ..
            } => place_of(operand).is_some() && !Self::has_call(operand),
            Expression::Identifier { .. } | Expression::FieldAccess { .. } => {
                text.starts_with('&') && path_of(arg).is_some()
            }
            _ => false,
        }
    }

    fn has_call(e: &Expression<'_>) -> bool {
        matches!(e, Expression::Call { .. } | Expression::MethodCall { .. })
            || children(e).into_iter().any(Self::has_call)
    }

    /// Whether `e` uses `place` (or a place overlapping it) in the way `touch` names.
    fn expression_touches_place(&self, e: &Expression<'ast>, place: &str, touch: Touch) -> bool {
        match e {
            // Statements and closure bodies are not walked place by place: any mention of the root binding counts.
            Expression::Block { statements, .. } => block_mentions(statements, place_root(place)),
            Expression::Closure { body, .. } => {
                Self::expression_mentions_root(body, place_root(place))
            }
            Expression::Identifier { name, .. } if touch == Touch::AnyUse => overlaps(name, place),
            Expression::FieldAccess { .. } if touch == Touch::AnyUse && path_of(e).is_some() => {
                path_of(e).is_some_and(|p| overlaps(&p, place))
            }
            Expression::Unary {
                op: UnaryOp::MutRef,
                operand,
                ..
            } if place_of(operand).is_some_and(|p| overlaps(&p, place)) => true,
            Expression::MethodCall {
                object,
                method,
                arguments,
                ..
            } if touch == Touch::Change => {
                let on_place = place_of(object).is_some_and(|p| overlaps(&p, place));
                // Passing the place itself on may borrow it mutably (an inferred `&mut` formal).
                let passes_place = arguments
                    .iter()
                    .any(|(_, a)| Self::is_bare_place_overlapping(a, place));
                (on_place && self.method_call_changes_receiver(object, method))
                    || passes_place
                    || children(e)
                        .into_iter()
                        .any(|c| self.expression_touches_place(c, place, touch))
            }
            Expression::Call { arguments, .. } if touch == Touch::Change => {
                arguments
                    .iter()
                    .any(|(_, a)| Self::is_bare_place_overlapping(a, place))
                    || children(e)
                        .into_iter()
                        .any(|c| self.expression_touches_place(c, place, touch))
            }
            _ => children(e)
                .into_iter()
                .any(|c| self.expression_touches_place(c, place, touch)),
        }
    }

    fn is_bare_place_overlapping(arg: &Expression<'_>, place: &str) -> bool {
        matches!(
            arg,
            Expression::Identifier { .. } | Expression::FieldAccess { .. }
        ) && path_of(arg).is_some_and(|p| overlaps(&p, place))
    }

    fn expression_mentions_root(e: &Expression<'_>, root: &str) -> bool {
        match e {
            Expression::Identifier { name, .. } => name == root,
            Expression::Block { statements, .. } => block_mentions(statements, root),
            _ => children(e)
                .into_iter()
                .any(|c| Self::expression_mentions_root(c, root)),
        }
    }

    /// The method's declared receiver is `&mut self`: the IR's solved receiver, or the std surface / the
    /// program's own signatures.
    fn method_call_changes_receiver(&self, object: &Expression<'ast>, method: &str) -> bool {
        if self.ir_receiver_is_mut(object, method) {
            return true;
        }
        let receiver = self
            .infer_expression_type(object)
            .as_ref()
            .and_then(Self::type_to_name);
        let receiver = receiver.map(|r| r.split('<').next().unwrap_or(&r).to_string());
        crate::analyzer::stdlib_method_traits::method_mutates_receiver_qualified(
            method,
            receiver.as_deref(),
            &self.signature_registry,
        )
    }
}
