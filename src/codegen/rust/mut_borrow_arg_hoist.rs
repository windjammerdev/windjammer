//! A call that borrows a place mutably for one argument (or for its `&mut self` receiver) while a later argument
//! uses the same place: `rand_point(rng, 6, rng.below(4) as f32)` is emitted as
//! `rand_point(&mut rng, 6_usize, rng.below(4_u64) as f32)`, which rustc refuses (E0499: the `&mut rng` borrow is
//! live while `rng.below` borrows it again). The later arguments are evaluated into temps first, in source order:
//! `{ let __wj_arg2 = rng.below(4_u64) as f32; rand_point(&mut rng, 6_usize, __wj_arg2) }`.
//!
//! Evaluation order is the interpreter's: the receiver, then each argument, left to right. Everything up to the
//! last conflicting argument is evaluated before the call, in that order:
//! - an argument with an effect is hoisted into `__wj_argN`;
//! - a borrowed place stays in the call (a borrow cannot be hoisted past a later use of its place), but each index
//!   operand in it (`v[c.next()]`, `bags[c.next()].put(..)`) is evaluated into a `__wj_idx*` temp first;
//! - a shared borrow `&place` that a hoisted argument may change becomes a snapshot
//!   (`let __wj_argN = (place).clone();`), the copy the interpreter passes;
//! - literals stay. A closure, a receiver that is not a place, or a by-value or shared receiver that a hoisted
//!   argument may change cannot keep its order: nothing is hoisted and rustc reports the conflict.
//!
//! Places are binding and field paths (`element_borrow_conflict::path_of`); whether a method changes its receiver
//! comes from the IR's solved receiver or the receiver type's declared signature. Disjoint places
//! (`f(&mut a.x, a.y)`, `f(&mut a, b.next())`) are left alone. A `&mut self` receiver on a binding or field path
//! uses Rust's two-phase borrow, so only a later change of the place conflicts (`v.push(v.pop())`; `v.push(v.len())`
//! compiles as written). Through an index (`v[i].push(v.len())`, `IndexMut`) any later use conflicts.

use crate::analyzer::task_structure::{block_mentions, children};
use crate::parser::{Expression, UnaryOp};

use super::element_borrow_conflict::{overlaps, path_of, written_path};
use super::CodeGenerator;

/// How a later argument has to touch a borrowed place to matter.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Touch {
    /// An explicit `&mut place` argument: any later use of the place conflicts.
    AnyUse,
    /// A two-phase `&mut self` receiver: only a declared change of the place conflicts.
    Change,
    /// A value that must not see a later change: a change, counting a method on a receiver of unknown type.
    MayChange,
}

/// A place the call borrows mutably: argument `index` (`None` for the receiver), the place, and what conflicts.
struct MutBorrow {
    index: Option<usize>,
    place: String,
    touch: Touch,
}

/// The receiver of a method call and its emitted text.
type Receiver<'r, 'ast> = (&'r Expression<'ast>, &'r mut String);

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

/// The non-literal index operands of a place chain (`a[i].b[j]`: `i`, then `j`) in evaluation order. False when
/// `e` is not a chain of a binding, fields and indexes (seen through `&`, `&mut` and `*`).
fn place_index_operands<'e, 'ast>(
    e: &'e Expression<'ast>,
    out: &mut Vec<&'e Expression<'ast>>,
) -> bool {
    match e {
        Expression::Unary {
            op: UnaryOp::Ref | UnaryOp::MutRef | UnaryOp::Deref,
            operand,
            ..
        } => place_index_operands(operand, out),
        Expression::Identifier { .. } => true,
        Expression::FieldAccess { object, .. } => place_index_operands(object, out),
        Expression::Index { object, index, .. } => {
            let ok = place_index_operands(object, out);
            if !matches!(index, Expression::Literal { .. }) {
                out.push(index);
            }
            ok
        }
        _ => false,
    }
}

/// `{ decls call }` when anything was hoisted.
fn wrap(decls: &str, call: String) -> String {
    if decls.is_empty() {
        call
    } else {
        format!("{{ {decls}{call} }}")
    }
}

impl<'ast> CodeGenerator<'ast> {
    /// Records the text an index operand was emitted as, for [`Self::hoist_place_indexes`].
    pub(in crate::codegen::rust) fn record_index_text(
        &mut self,
        index: &Expression<'ast>,
        text: &str,
    ) {
        let key = std::ptr::from_ref(index) as usize;
        self.idiom.emitted_index_texts.insert(key, text.to_string());
    }

    /// Free-function call: hoist arguments after an argument emitted as a `&mut` borrow of a place that a later
    /// argument uses. Returns the `let` declarations to put before the call (empty when nothing is hoisted).
    pub(in crate::codegen::rust) fn hoist_args_after_mut_place_borrow(
        &self,
        arguments: &[(Option<String>, &'ast Expression<'ast>)],
        args: &mut [String],
    ) -> String {
        let borrows = self.mut_place_borrowed_args(arguments, args);
        self.hoist_conflicting_args(None, arguments, args, &borrows)
    }

    /// `{ decls call }` for a free-function call (see [`Self::hoist_args_after_mut_place_borrow`]).
    pub(in crate::codegen::rust) fn with_arg_hoists(decls: &str, call: String) -> String {
        wrap(decls, call)
    }

    /// Method call: as [`Self::hoist_args_after_mut_place_borrow`], plus the receiver when the method takes
    /// `&mut self` (the IR's solved receiver, the resolved signature or the receiver type's declaration). Nothing
    /// is hoisted when the call already extracts `self` borrows into temps.
    pub(in crate::codegen::rust) fn hoist_mut_place_args(
        &self,
        (object, obj_str): Receiver<'_, 'ast>,
        method: &str,
        sig: Option<&crate::analyzer::FunctionSignature>,
        arguments: &[(Option<String>, &'ast Expression<'ast>)],
        self_borrow_temps: &[(String, String)],
        args: &mut [String],
    ) -> String {
        if !self_borrow_temps.is_empty() {
            return String::new();
        }
        let mut borrows = self.mut_place_borrowed_args(arguments, args);
        let receiver_is_mut = sig.is_some_and(|s| {
            s.has_self_receiver
                && matches!(
                    s.param_ownership.first(),
                    Some(crate::analyzer::OwnershipMode::MutBorrowed)
                )
        }) || self.method_call_changes_receiver(object, method, false);
        if let Some(place) = place_of(object).filter(|_| receiver_is_mut) {
            // `IndexMut` takes no two-phase borrow: through an index, any later use of the place conflicts.
            let touch = if path_of(object).is_some() {
                Touch::Change
            } else {
                Touch::AnyUse
            };
            borrows.push(MutBorrow {
                index: None,
                place,
                touch,
            });
        }
        self.hoist_conflicting_args(Some((object, obj_str)), arguments, args, &borrows)
    }

    /// The method call's text wrapped in its temps: the `self` borrow extraction (E0499), or the arguments
    /// hoisted ahead of a `&mut` borrow ([`Self::hoist_mut_place_args`]).
    pub(in crate::codegen::rust) fn wrap_call_temps(
        self_borrow_temps: &[(String, String)],
        hoists: &str,
        base_expr: String,
    ) -> String {
        let mut decls = String::new();
        for (name, value) in self_borrow_temps {
            decls.push_str(&format!("let {name} = {value}; "));
        }
        let decls = if decls.is_empty() {
            hoists
        } else {
            decls.as_str()
        };
        wrap(decls, base_expr)
    }

    /// Arguments passed as a mutable borrow of a place: emitted `&mut place`, or a binding that already is a
    /// `&mut T` passed on as itself (an implicit reborrow). A local that shadows a `&mut` parameter is owned.
    fn mut_place_borrowed_args(
        &self,
        arguments: &[(Option<String>, &'ast Expression<'ast>)],
        args: &[String],
    ) -> Vec<MutBorrow> {
        let mut out = Vec::new();
        for (i, ((_, arg), text)) in arguments.iter().zip(args.iter()).enumerate() {
            let emitted_mut_borrow = text.starts_with("&mut ");
            let mut_ref_binding = !text.starts_with('&')
                && matches!(arg, Expression::Identifier { name, .. }
                    if !self.binding_is_owned_local(name) && self.identifier_already_mut_ref(name));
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

    /// Finds the last argument that conflicts with a borrow, then evaluates the receiver's index operands and
    /// every argument up to that one in source order. The texts change only when every part keeps its order.
    fn hoist_conflicting_args(
        &self,
        receiver: Option<Receiver<'_, 'ast>>,
        arguments: &[(Option<String>, &'ast Expression<'ast>)],
        args: &mut [String],
        borrows: &[MutBorrow],
    ) -> String {
        let n = arguments.len().min(args.len());
        // The borrowed arguments stay in the call: hoisting `rng` of a `&mut Rng` binding would move the reference.
        let stay: Vec<bool> = (0..n)
            .map(|k| {
                borrows.iter().any(|b| b.index == Some(k))
                    || Self::argument_is_side_effect_free(arguments[k].1, &args[k])
            })
            .collect();
        let mut last_conflict: Option<usize> = None;
        for b in borrows {
            let first_later = b.index.map_or(0, |i| i + 1);
            for j in first_later..n {
                // A later borrow of the same place cannot be fixed by evaluating it first.
                if !stay[j] && self.expression_touches_place(arguments[j].1, &b.place, b.touch) {
                    last_conflict = Some(last_conflict.map_or(j, |l| l.max(j)));
                }
            }
        }
        let Some(last) = last_conflict else {
            return String::new();
        };
        // A hoisted argument from `from` on may change `place` before a part that stays in the call reads it.
        let changed_by_hoist = |from: usize, place: &str| {
            (from..=last).any(|j| {
                !stay[j] && self.expression_touches_place(arguments[j].1, place, Touch::MayChange)
            })
        };
        let mut decls = String::new();
        let mut receiver_text = None;
        if let Some((object, obj_str)) = receiver {
            let mut text = obj_str.clone();
            let receiver_borrowed = borrows.iter().any(|b| b.index.is_none());
            let kept = match place_of(object) {
                Some(place) => {
                    (receiver_borrowed || !changed_by_hoist(0, &place))
                        && self.hoist_place_indexes(object, &mut text, "__wj_recv_idx", &mut decls)
                }
                None => matches!(object, Expression::Literal { .. }),
            };
            if !kept {
                return String::new();
            }
            receiver_text = Some((obj_str, text));
        }
        let mut new_args: Vec<String> = args[..n].to_vec();
        for (k, text) in new_args.iter_mut().enumerate().take(last + 1) {
            let arg = arguments[k].1;
            let index_prefix = format!("__wj_idx{k}_");
            let kept = if !stay[k] {
                let temp = format!("__wj_arg{k}");
                decls.push_str(&format!("let {temp} = {text}; "));
                *text = temp;
                true
            } else if borrows.iter().any(|b| b.index == Some(k)) {
                self.hoist_place_indexes(arg, text, &index_prefix, &mut decls)
            } else {
                match arg {
                    Expression::Literal { .. } => true,
                    Expression::Closure { .. } => false,
                    _ => match place_of(arg) {
                        Some(place) if changed_by_hoist(k + 1, &place) => {
                            Self::snapshot(k, text, &mut decls)
                        }
                        Some(_) => self.hoist_place_indexes(arg, text, &index_prefix, &mut decls),
                        None => false,
                    },
                }
            };
            if !kept {
                return String::new();
            }
        }
        args[..n].clone_from_slice(&new_args);
        if let Some((obj_str, text)) = receiver_text {
            *obj_str = text;
        }
        decls
    }

    /// A place that a later hoisted argument may change, evaluated in order: a value is moved or copied into
    /// `let __wj_argK = text;`, a shared borrow `&place` becomes a copy (`let __wj_argK = (place).clone();`,
    /// `&__wj_argK` in the call). A `&mut` borrow cannot be taken early: false.
    fn snapshot(k: usize, text: &mut String, decls: &mut String) -> bool {
        if text.starts_with("&mut ") {
            return false;
        }
        let temp = format!("__wj_arg{k}");
        match text.strip_prefix('&') {
            Some(inner) => {
                decls.push_str(&format!("let {temp} = ({inner}).clone(); "));
                *text = format!("&{temp}");
            }
            None => {
                decls.push_str(&format!("let {temp} = {text}; "));
                *text = temp;
            }
        }
        true
    }

    /// Evaluates each index operand of the place `e` into a temp (`let __wj_idx0_0 = c.next() as usize; `) and
    /// puts the temp into the emitted text, in order. False when an operand's emitted text is not found (a map
    /// key, a slice range, a place that is not a chain): the caller then hoists nothing.
    fn hoist_place_indexes(
        &self,
        e: &Expression<'ast>,
        text: &mut String,
        prefix: &str,
        decls: &mut String,
    ) -> bool {
        let mut operands = Vec::new();
        if !place_index_operands(e, &mut operands) {
            return false;
        }
        let mut from = 0;
        for (m, index) in operands.into_iter().enumerate() {
            let key = std::ptr::from_ref(index) as usize;
            let Some(emitted) = self.idiom.emitted_index_texts.get(&key) else {
                return false;
            };
            let needle = format!("[{emitted}]");
            let Some(at) = text[from..].find(&needle).map(|p| p + from) else {
                return false;
            };
            let temp = format!("{prefix}{m}");
            decls.push_str(&format!("let {temp} = {emitted}; "));
            text.replace_range(at..at + needle.len(), &format!("[{temp}]"));
            from = at + temp.len() + 2;
        }
        true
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
        let change = touch != Touch::AnyUse;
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
            } if change => {
                let on_place = place_of(object).is_some_and(|p| overlaps(&p, place));
                // Passing the place, or an element of it, on may borrow it mutably (an inferred `&mut` formal).
                let passes_place = arguments.iter().any(|(_, a)| Self::passes_place(a, place));
                let unknown = touch == Touch::MayChange;
                (on_place && self.method_call_changes_receiver(object, method, unknown))
                    || passes_place
                    || children(e)
                        .into_iter()
                        .any(|c| self.expression_touches_place(c, place, touch))
            }
            Expression::Call { arguments, .. } if change => {
                arguments.iter().any(|(_, a)| Self::passes_place(a, place))
                    || children(e)
                        .into_iter()
                        .any(|c| self.expression_touches_place(c, place, touch))
            }
            _ => children(e)
                .into_iter()
                .any(|c| self.expression_touches_place(c, place, touch)),
        }
    }

    /// The argument passes the place, or a part of it (`v`, `v.x`, `v[0]`, `s.lists[i]`), on to a formal that may
    /// borrow it mutably. An explicit shared borrow (`&v`) cannot change it.
    fn passes_place(arg: &Expression<'_>, place: &str) -> bool {
        !matches!(
            arg,
            Expression::Unary {
                op: UnaryOp::Ref,
                ..
            }
        ) && place_of(arg).is_some_and(|p| overlaps(&p, place))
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

    /// The method's declared receiver is `&mut self`: the IR's solved receiver, or the signature of the receiver
    /// type's method (the program's own, then the std surface). A receiver of unknown type answers `unknown`:
    /// `false` where a wrong yes would hoist, `true` where a wrong no would hide a change from a snapshot check.
    fn method_call_changes_receiver(
        &self,
        object: &Expression<'ast>,
        method: &str,
        unknown: bool,
    ) -> bool {
        if self.ir_receiver_is_mut(object, method) {
            return true;
        }
        let receiver = self
            .infer_expression_type(object)
            .as_ref()
            .and_then(Self::type_to_name);
        let Some(receiver) = receiver else {
            return unknown;
        };
        let receiver = receiver.split('<').next().unwrap_or(&receiver);
        crate::analyzer::stdlib_method_traits::method_mutates_receiver_qualified(
            method,
            Some(receiver),
            &self.signature_registry,
        )
    }
}
