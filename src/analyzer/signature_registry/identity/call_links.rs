//! Which signature a call names, by the kind of call: `recv.f(..)` names a method and `f(..)` a free function (or a
//! sibling method of the impl it stands in), so neither ever reads the other's declaration, whatever names they share.

use crate::analyzer::stdlib_method_traits::stdlib_receiver_lookup_candidates;

use super::{key_is_builtin_type_method, FunctionSignature, SignatureRegistry};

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

    /// The method `recv.method(..)` calls when `recv`'s type `ty` declares no `method` of its own: the one a trait that `ty`
    /// implements declares (a default body), or, when `ty` is a trait, one it requires.
    pub fn trait_method_of(&self, ty: &str, method: &str) -> Option<&FunctionSignature> {
        let mut known = stdlib_receiver_lookup_candidates(ty);
        let mut next = 0;
        while next < known.len() {
            let traits: Vec<&String> = self
                .declared_types()
                .filter_map(|types| types.traits_of(&known[next]))
                .flatten()
                .collect();
            let declared = traits.iter().find_map(|t| {
                self.signature_declared_at(&format!("{t}::{method}"))
                    .filter(|s| s.has_self_receiver)
            });
            if declared.is_some() {
                return declared;
            }
            let new: Vec<String> = traits
                .into_iter()
                .filter(|t| !known.contains(t))
                .cloned()
                .collect();
            known.extend(new);
            next += 1;
        }
        None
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
