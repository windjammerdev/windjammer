//! Which signature a call names, by the kind of call: `recv.f(..)` names a method and `f(..)` a free function (or a
//! sibling method of the impl it stands in), so neither ever reads the other's declaration, whatever names they share.

use super::{key_is_builtin_type_method, FunctionSignature, SignatureRegistry};
use crate::parser::Type;

impl SignatureRegistry {
    /// Every function declared as `<path>::name`, nearest layer first, as `(layer, key, signature)`. A key that a nearer
    /// layer declares again stands once.
    fn declared_under(&self, name: &str) -> Vec<(usize, &str, &FunctionSignature)> {
        let nearer_has = |layer: usize, key: &String| {
            self.layers()
                .take(layer)
                .any(|reg| reg.signatures.contains_key(key))
        };
        let mut declared = Vec::new();
        for (layer, reg) in self.layers().enumerate() {
            let keys = reg
                .method_index
                .get(name)
                .into_iter()
                .flatten()
                .filter(|key| !nearer_has(layer, key));
            declared.extend(
                keys.filter_map(|key| Some((layer, key.as_str(), reg.signatures.get(key)?))),
            );
        }
        declared
    }

    /// The method the bare name `method` can name when the receiver's type is not known: the only one declared under
    /// that name in the nearest layer that declares any, unless a builtin value type (`Vec`, `String`, ..) has one
    /// too. A free function registered under the same name is not a candidate.
    pub fn only_method_named(&self, method: &str) -> Option<&FunctionSignature> {
        let methods: Vec<_> = self
            .declared_under(method)
            .into_iter()
            .filter(|(_, _, s)| s.has_self_receiver)
            .collect();
        let Some((nearest, only, sig)) = methods.first().copied() else {
            // a trait or impl method known only by its bare name
            return self
                .signature_declared_at(method)
                .filter(|s| s.has_self_receiver);
        };
        let another = methods[1..].iter().any(|(layer, key, _)| {
            *layer == nearest || (*key != only && key_is_builtin_type_method(key))
        });
        (!another).then_some(sig)
    }

    /// What the builtin value types (`Vec`, `String`, ..) declare `recv.method(..)` to return, when all that have such a
    /// method agree. It holds for any of them, so it says what to expect of a receiver whose type is not known.
    pub fn builtin_types_return(&self, method: &str, args: usize) -> Option<&Type> {
        let mut declared = self.declared_under(method);
        declared.retain(|(_, key, s)| {
            key_is_builtin_type_method(key) && s.param_ownership.len() == args + 1
        });
        let first = declared.first()?.2.return_type.as_ref()?;
        let agree =
            |(_, _, s): &(usize, &str, &FunctionSignature)| s.return_type.as_ref() == Some(first);
        declared.iter().all(agree).then_some(first)
    }

    /// The method `recv.method(..)` calls when `recv`'s type declares no `method` of its own: a trait's (a default
    /// body, a bound, a trait object), when one trait method has that name.
    pub fn only_trait_method_named(&self, method: &str) -> Option<&FunctionSignature> {
        let of_a_trait = |key: &str, s: &FunctionSignature| {
            s.has_self_receiver && self.key_may_name_method_of_known_receiver(key)
        };
        let mut named = self
            .declared_under(method)
            .into_iter()
            .filter(|(_, key, s)| of_a_trait(key, s))
            .map(|(_, _, s)| s);
        let first = named.next()?;
        named
            .all(|s| s.param_ownership == first.param_ownership && s.declares_same_function(first))
            .then_some(first)
    }

    /// The function a bare call `name(..)` names: the free function registered under `name`, else the method of the
    /// impl the call stands in (`enclosing_type`; a sibling call needs no `self.`), else the one free function a
    /// module declares under that name.
    pub fn function_of_bare_call(
        &self,
        name: &str,
        enclosing_type: Option<&str>,
    ) -> Option<&FunctionSignature> {
        let free = self
            .signature_declared_at(name)
            .filter(|s| !s.has_self_receiver);
        free.or_else(|| self.signature_declared_at(&format!("{}::{name}", enclosing_type?)))
            .or_else(|| {
                let mut declared = self.declared_under(name).into_iter();
                let (nearest, _, sig) = declared.next()?;
                let another = declared
                    .any(|(layer, key, _)| layer == nearest || key_is_builtin_type_method(key));
                (!another && !sig.has_self_receiver).then_some(sig)
            })
    }
}
