//! The declared type of a call whose result a loop iterates, a `match` takes apart or a `let` binds. A reference in it
//! is a part of the receiver (`v.iter()` hands out `&T`, `m.get(k)` an `Option<&V>`), which is how `element_views`
//! tells a part of a shared value from a value of the caller's own.

use super::*;

impl<'a, 'ast> AstConstraintWalker<'a, 'ast> {
    /// Record the declared type of `e` when it is a call and its declarations say it.
    pub(super) fn record_call_type(&mut self, e: &Expression<'ast>) {
        if let Some(ty) = self.call_type(e) {
            self.call_types
                .insert(crate::ir::numeric_defaults::node_id(e), ty);
        }
    }

    /// Record the declared type of the value `let x: annotation = value` binds. An annotation without a reference says
    /// that the binding owns its value, so nothing is looked up for it.
    pub(super) fn record_bound_call_type(
        &mut self,
        annotation: Option<&Type>,
        value: &Expression<'ast>,
    ) {
        if annotation.is_none_or(crate::ir::element_views::mentions_reference) {
            self.record_call_type(value);
        }
    }

    /// The static type of a call, link by link (`v.iter().enumerate()`, `v.max_by_key(f)`).
    fn call_type(&self, e: &Expression<'ast>) -> Option<Type> {
        let Expression::MethodCall {
            object,
            method,
            type_args,
            ..
        } = e
        else {
            return self
                .static_type(e)
                .filter(|_| matches!(e, Expression::Call { .. } | Expression::TryOp { .. }));
        };
        let receiver = self.call_type(object).or_else(|| self.static_type(object));
        let declared = receiver.zip(self.core_surface).and_then(|(r, surface)| {
            surface.selected_element(&r, method).or_else(|| {
                surface
                    .method_signature(&r, method, type_args.as_deref().unwrap_or(&[]))?
                    .ret
            })
        });
        declared
            .filter(|t| !numeric::contains_generic(t))
            .or_else(|| self.static_type(e))
    }
}
