//! What a call names, by the declarations of the file it stands in (`resolve::CallFacts`): a callee that a parameter or a
//! `let` binds (`let join = |a, b| ..; join(x, y)`) is that value and links to no declared function, and a receiver whose
//! type is declared links its method to that type. Names that other declarations share decide neither.

use super::core_types::{pointed_at, receiver_name};
use super::stdlib_method_traits::lookup_callable_signature;
use super::{Analyzer, FunctionSignature, ReceiverTypes, SignatureRegistry};
use crate::parser::Expression;
use crate::resolve::ReceiverType;

/// The callee name of a call through a local value (`let join = |a, b| ..`, a `fn(..)` parameter): no declaration is
/// registered under it, so every lookup takes the no-signature path. Not an identifier, so no program can declare it.
pub const LOCAL_CALLEE: &str = "<local value>";

/// How a call names its callee.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CalleeForm {
    /// `f(..)`: a free function.
    Bare,
    /// `m::f(..)`, `m.f(..)`: a function of a module, or an associated function of a type.
    Path,
    /// `recv.f(..)`: a method.
    Method,
}

impl<'ast> Analyzer<'ast> {
    /// The name the callee `f` of `f(..)` links by: `f`, or [`LOCAL_CALLEE`] when a local value shadows every function.
    pub(crate) fn link_name<'n>(&self, callee: &Expression<'_>, name: &'n str) -> &'n str {
        match self.call_facts.is_local_callee(callee) {
            true => LOCAL_CALLEE,
            false => name,
        }
    }

    /// The type of every method receiver the declarations fix it for; `registry` holds the functions of the other files.
    pub(super) fn typed_receivers(&self, registry: &SignatureRegistry) -> ReceiverTypes {
        let named = |ty: &ReceiverType| match ty {
            ReceiverType::Named(name) => Some(name.clone()),
            ReceiverType::Core(t) => receiver_name(t),
            ReceiverType::Open(way) => receiver_name(&pointed_at(self.open_type(way, registry)?)),
        };
        let keyed = |name: &String| {
            let path = self.imported_paths.get(name);
            !path.is_some_and(|p| registry.std_type_shares_its_key(p))
        };
        let known = self.call_facts.receivers.iter();
        known
            .filter_map(|(at, ty)| Some((*at, named(ty.as_ref()?).filter(keyed)?)))
            .collect()
    }

    /// The type of the receiver of `recv.f(..)` when the declarations fix it: `let d = Door { .. }`, a parameter
    /// `d: Door`, an element of `doors: Vec<Door>`, or `let d = open_door()` with the result another file declares.
    pub(crate) fn declared_receiver_type(&self, receiver: &Expression<'_>) -> Option<String> {
        let at = receiver as *const Expression<'_> as usize;
        self.receiver_types.get(&at).cloned()
    }

    /// [`Self::declared_receiver_type`], where that type declares `method` itself or by a trait. A type that has no such
    /// method (`self.grid.clear()` for a `Grid` without one) says nothing of the call.
    pub(super) fn receiver_declaring(
        &self,
        receiver: &Expression<'_>,
        method: &str,
        registry: &SignatureRegistry,
    ) -> Option<String> {
        self.declared_receiver_type(receiver)
            .filter(|ty| lookup_callable_signature(method, Some(ty), registry).is_some())
    }

    /// `recv.f(..)` calls a method of the value `recv`, not the function `f` of a module `recv`.
    pub(crate) fn receiver_is_value(&self, receiver: &Expression<'_>) -> bool {
        self.call_facts
            .receivers
            .contains_key(&(receiver as *const Expression<'_> as usize))
    }

    /// The function `module.f(..)` calls (`station_builder.set_if(grid)` parses as a method call): `f` of a module this
    /// file names. A receiver that is a value (`d.items.remove(k)`, `loader.load(path)`) calls a method: `None`.
    pub(crate) fn module_dot_callee<'r>(
        &self,
        object: &Expression,
        method: &str,
        registry: &'r SignatureRegistry,
    ) -> Option<&'r FunctionSignature> {
        let Expression::Identifier { name, .. } = object else {
            return None;
        };
        if self.receiver_is_value(object) {
            return None;
        }
        let free = |sig: &&FunctionSignature| !sig.has_self_receiver;
        let declared = registry
            .signature_declared_at(&format!("{name}::{method}"))
            .filter(free);
        declared.or_else(|| {
            let module = self.imported_paths.get(name)?;
            let by_path = registry
                .imported_free_function(&format!("{module}::{method}"))
                .map(|(_, sig)| sig);
            by_path.filter(free)
        })
    }

    /// The signature `object.method(..)` calls: a module's function, or the method of the receiver's declared type. None
    /// where no declaration types the receiver: the name alone says nothing of what is called.
    pub(crate) fn callee_of_method_call<'r>(
        &self,
        object: &Expression,
        method: &str,
        registry: &'r SignatureRegistry,
    ) -> Option<&'r FunctionSignature> {
        self.module_dot_callee(object, method, registry)
            .or_else(|| {
                let receiver = self.declared_receiver_type(object);
                lookup_callable_signature(method, receiver.as_deref(), registry)
            })
    }
}
