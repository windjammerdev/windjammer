//! The types of locals whose value is a std call: `let rest = text.substring(1, 4)` holds the string std declares.
//!
//! Type inference has no type for some of these values. `CodeGenerator::receiver` asks here for them, so the next call on
//! the local is decided by a declaration too.

use std::collections::{BTreeMap, HashSet};

use crate::codegen::rust::CodeGenerator;
use crate::parser::{Expression, Type};

/// By name, the bindings of the scopes that are open, outermost first: the scope depth and the declared type. `None` is a
/// binding of another kind, which hides the one around it.
#[derive(Debug, Default)]
pub(in crate::codegen::rust) struct StdCallLocals(BTreeMap<String, Vec<(usize, Option<Type>)>>);

impl StdCallLocals {
    /// `name` is bound at `depth`. A value of another kind is recorded only where there is a binding to hide.
    fn bind(&mut self, name: &str, depth: usize, ty: Option<Type>) {
        if ty.is_none() && !self.0.contains_key(name) {
            return;
        }
        let bindings = self.0.entry(name.to_string()).or_default();
        bindings.retain(|(at, _)| *at < depth);
        bindings.push((depth, ty));
    }

    /// The names in `bound` are bound at `depth` to values of another kind.
    fn hide(&mut self, bound: &HashSet<String>, depth: usize) {
        for (name, bindings) in &mut self.0 {
            if bound.contains(name) {
                bindings.retain(|(at, _)| *at < depth);
                bindings.push((depth, None));
            }
        }
    }

    /// Forgets what was bound at `depth` or deeper.
    fn end_scopes_from(&mut self, depth: usize) {
        self.0.retain(|_, bindings| {
            bindings.retain(|(at, _)| *at < depth);
            !bindings.is_empty()
        });
    }

    fn get(&self, name: &str, depth: usize) -> Option<&Type> {
        self.0
            .get(name)?
            .iter()
            .rev()
            .find(|(at, _)| *at <= depth)?
            .1
            .as_ref()
    }
}

impl<'ast> CodeGenerator<'ast> {
    /// Remembers the type std declares for the value of `let name = x.method(..)`; any other value of `name` has none here.
    pub(in crate::codegen::rust) fn note_std_call_local(
        &mut self,
        name: Option<&str>,
        value: &Expression<'ast>,
    ) {
        let Some(name) = name else { return };
        let declared = match value {
            Expression::MethodCall { .. } => self.receiver(value).into_type(),
            _ => None,
        };
        self.idiom
            .std_call_locals
            .bind(name, self.local_variable_scopes.len(), declared);
    }

    /// The declared type of a local that holds the result of a std call.
    pub(super) fn std_call_local_type(&self, object: &Expression<'ast>) -> Option<Type> {
        let Expression::Identifier { name, .. } = object else {
            return None;
        };
        if self.user_closure_params.contains(name) {
            return None;
        }
        self.idiom
            .std_call_locals
            .get(name, self.local_variable_scopes.len())
            .cloned()
    }

    /// `let (a, b) = ..`: the names are other values from here on.
    pub(in crate::codegen::rust) fn bind_in_current_scope(&mut self, bound: HashSet<String>) {
        let depth = self.local_variable_scopes.len();
        self.idiom.std_call_locals.hide(&bound, depth);
        if let Some(scope) = self.local_variable_scopes.last_mut() {
            scope.extend(bound);
        }
    }

    /// Opens the scope of a function or of a pattern's bindings: they are other values than the locals of the same names around it.
    pub(in crate::codegen::rust) fn enter_binding_scope(&mut self, bound: HashSet<String>) {
        let depth = self.local_variable_scopes.len() + 1;
        // a name bound in a scope of this depth that has ended is not bound here
        self.idiom.std_call_locals.end_scopes_from(depth);
        self.idiom.std_call_locals.hide(&bound, depth);
        self.local_variable_scopes.push(bound);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_binding_hides_the_one_around_it_until_its_scope_ends() {
        let mut l = StdCallLocals::default();
        l.bind("rest", 1, Some(Type::String));
        l.end_scopes_from(2);
        l.hide(&HashSet::from(["rest".to_string()]), 2);
        assert_eq!(l.get("rest", 2), None);
        assert_eq!(l.get("rest", 1), Some(&Type::String));
        l.end_scopes_from(2);
        assert_eq!(
            l.get("rest", 2),
            Some(&Type::String),
            "the next scope does not bind it"
        );
        l.bind("rest", 1, None);
        assert_eq!(l.get("rest", 1), None);
    }
}
