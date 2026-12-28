//! WJ0003: a fixed-size array (`[T; N]`) where a list (`Vec<T>`) is declared, and a list where an array is declared.
//!
//! The two are distinct types (SPEC-TYP-005): rustc rejects either one in the other's place (E0308), so the checker,
//! and with it `wj run --interpret`, rejects them too instead of running a program the compiled build refuses.
//! Only DECLARATIONS are judged, on both sides. The value is an array or a list by declaration: a parameter or an
//! annotated `let` (bound once), the declared return of a project function, associated function or method, or a
//! declared struct field. A list literal is never judged, because it takes the type its slot declares. The slot is an
//! owned `Vec<T>` or `[T; N]` declared for a call argument, a struct field, a return value, an annotated `let` or an
//! assignment; a reference slot (`&[T]`) is not judged, since the Rust backend emits it as a slice, which an array
//! also fills.
//!
//! One conversion of the Rust backend is honored: a local bound to a list literal and stored into an array field of a
//! struct literal becomes that array (`.try_into().unwrap()`), so that one store is not judged.
//!
//! An array where a list is declared gets the machine-applicable fix `Vec::from(value)` when the element types are
//! the same; a list where an array is declared gets a hint only (its length is not known from declarations).

use super::*;
use crate::type_display::format_wj_type;

/// Which of the two sequence types a declared type is, when it is one of them by value.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Shape {
    Array,
    List,
}

/// The shape of an owned declared type (`[T; N]` or `Vec<T>`); references and everything else have none.
pub(super) fn shape(t: &Type) -> Option<Shape> {
    match t {
        Type::Array(..) => Some(Shape::Array),
        Type::Reference(_) | Type::MutableReference(_) => None,
        t if crate::type_classification::type_is_vec_container(t) => Some(Shape::List),
        _ => None,
    }
}

/// The element type of an owned `[T; N]` or `Vec<T>`.
fn element(t: &Type) -> Option<&Type> {
    match t {
        Type::Array(e, _) | Type::Vec(e) => Some(e),
        Type::Parameterized(_, args) if args.len() == 1 => args.first(),
        _ => None,
    }
}

impl Checker<'_, '_, '_> {
    /// The declared array or list type of `e`, when its declaration says it is one.
    fn declared_sequence(&self, e: &Expression<'_>) -> Option<Type> {
        let ty = match e {
            Expression::Identifier { name, .. } => self.sequences.get(name).cloned(),
            Expression::Call { function, .. } => {
                let Expression::Identifier { name, .. } = &**function else {
                    return None;
                };
                let info = match name.rsplit_once("::") {
                    Some((head, func)) => match self
                        .cx
                        .idx
                        .method_sigs
                        .get(&(head.to_string(), func.to_string()))?
                        .as_slice()
                    {
                        [info] if !info.has_self => info,
                        _ => return None,
                    },
                    None => match self.project_fn(name)? {
                        [info] => info,
                        _ => return None,
                    },
                };
                if info.generic {
                    return None;
                }
                info.ret.clone()
            }
            Expression::MethodCall { object, method, .. } => {
                let ty = self.struct_of(object)?;
                let [info] = self
                    .cx
                    .idx
                    .method_sigs
                    .get(&(ty, method.to_string()))?
                    .as_slice()
                else {
                    return None;
                };
                if info.generic || !info.has_self {
                    return None;
                }
                info.ret.clone()
            }
            Expression::FieldAccess { object, field, .. } => {
                let ty = self.struct_of(object)?;
                let fields = self.known_struct_fields(&ty)?;
                fields
                    .iter()
                    .find(|(n, _)| n == field)
                    .map(|(_, t)| t.clone())
            }
            _ => None,
        }?;
        shape(&ty).is_some().then_some(ty)
    }

    /// Report `value` when it is an array by declaration and `want` declares a list, or the other way round.
    pub(super) fn sequence_into(&mut self, want: &Type, value: &Expression<'_>, what: &str) {
        let Some(slot) = shape(want) else { return };
        let Some(found) = self.declared_sequence(value) else {
            return;
        };
        if shape(&found) == Some(slot) {
            return;
        }
        let (e, f) = (format_wj_type(want), format_wj_type(&found));
        let mut d = Diagnostic::error(
            "WJ0003",
            format!("mismatched types: expected `{e}`, found `{f}`{what}"),
        );
        let shown = self.expr_span(value);
        if let Some(sp) = shown.clone().or_else(|| self.first_leaf_span(value)) {
            d = d.at(sp.with_label(format!("expected `{e}`, found `{f}`")));
        }
        if slot == Shape::Array {
            self.cx.out.push(d.with_help(format!(
                "a list is not a fixed-size array: declare `{f}` where `{e}` is declared, or build the array from the list's items"
            )));
            return;
        }
        let same_elements = element(want)
            .zip(element(&found))
            .is_some_and(|(a, b)| a == b);
        let text = shown.as_ref().and_then(|sp| {
            self.cx
                .loc
                .ix
                .text()
                .get(sp.byte_start..sp.byte_end)
                .map(str::to_string)
        });
        let conv = text.as_deref().map_or_else(
            || "Vec::from(the array)".to_string(),
            |t| format!("Vec::from({t})"),
        );
        d = d.with_help(format!("a fixed-size array is not a list: `{conv}` makes a list of its items, or declare `{e}` where `{f}` is declared"));
        if let (Some(sp), Some(t), true) = (shown, text, same_elements) {
            let mut fix = replace_fix(
                &sp,
                &format!("Vec::from({t})"),
                "make a list of the array's items with `Vec::from(..)`".to_string(),
            );
            fix.applicability = Applicability::MachineApplicable;
            d = d.with_fix(fix);
        }
        self.cx.out.push(d);
    }

    /// `f(a)`, `Type::make(a)` and `value.method(a)`: each argument against the declared parameter.
    pub(super) fn sequence_arguments(
        &mut self,
        callee: Callee<'_, '_>,
        arguments: &[(Option<String>, &Expression<'_>)],
    ) {
        if arguments.iter().any(|(label, _)| label.is_some()) {
            return;
        }
        let (params, label) = match callee {
            Callee::Fn(name) => {
                let info = match name.rsplit_once("::") {
                    Some((head, func)) => match self
                        .cx
                        .idx
                        .method_sigs
                        .get(&(head.to_string(), func.to_string()))
                        .map(Vec::as_slice)
                    {
                        Some([info]) if !info.has_self => Some(info),
                        _ => None,
                    },
                    None => match self.project_fn(name) {
                        Some([info]) => Some(info),
                        _ => None,
                    },
                };
                (
                    info.filter(|i| !i.generic).map(|i| i.params.clone()),
                    name.to_string(),
                )
            }
            Callee::Method(object, method) => {
                let info = self.struct_of(object).and_then(|ty| {
                    match self
                        .cx
                        .idx
                        .method_sigs
                        .get(&(ty, method.to_string()))
                        .map(Vec::as_slice)
                    {
                        Some([info]) if info.has_self && !info.generic => Some(info.params.clone()),
                        _ => None,
                    }
                });
                (info, method.to_string())
            }
        };
        let Some(params) = params else { return };
        if params.len() != arguments.len() {
            return;
        }
        let what = format!(" in argument of `{label}`");
        for ((_, arg), want) in arguments.iter().zip(&params) {
            self.sequence_into(want, arg, &what);
        }
    }

    /// `Grid { cells: a }`: each initializer against the declared field.
    pub(super) fn sequence_fields(&mut self, name: &str, fields: &[(String, &Expression<'_>)]) {
        let Some(declared) = self.known_struct_fields(name) else {
            return;
        };
        for (field, value) in fields {
            if let Some((_, ty)) = declared.iter().find(|(n, _)| n == field) {
                // A local bound to a list literal stored into an array field is that array: the Rust backend
                // converts it (`codegen::rust::list_literal_context::convert_into_declared_field`).
                let literal_local = matches!(value, Expression::Identifier { name, .. } if self.literal_lists.contains(name));
                if literal_local && shape(ty) == Some(Shape::Array) {
                    continue;
                }
                self.sequence_into(ty, value, &format!(" in field `{field}` of `{name}`"));
            }
        }
    }

    /// `target = value` for a binding or a field declared as an array or a list.
    pub(super) fn sequence_assignment(&mut self, target: &Expression<'_>, value: &Expression<'_>) {
        let slot = match target {
            Expression::Identifier { name, .. } => self
                .sequences
                .get(name)
                .cloned()
                .map(|t| (t, format!(" in assignment to `{name}`"))),
            Expression::FieldAccess { object, field, .. } => {
                let fields = self
                    .struct_of(object)
                    .and_then(|t| self.known_struct_fields(&t));
                fields
                    .and_then(|fs| fs.iter().find(|(n, _)| n == field))
                    .map(|(_, t)| (t.clone(), format!(" in assignment to `{field}`")))
            }
            _ => None,
        };
        if let Some((want, what)) = slot {
            self.sequence_into(&want, value, &what);
        }
    }
}
