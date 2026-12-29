//! What a program declares of its types beside their functions: which traits a type implements (or a trait requires) and
//! what each enum variant holds; of a dependency's types, what each struct holds too. A method the type does not declare
//! itself is one of those traits'; a value that a variant's pattern binds has the type declared here.

use crate::parser::{EnumVariantData, Item, Type};
use std::collections::{BTreeMap, BTreeSet};

/// `Named` of `shapes::Named<int>`.
fn leaf(path: &str) -> &str {
    let base = path.split('<').next().unwrap_or(path);
    base.rsplit("::").next().unwrap_or(base).trim()
}

#[derive(Debug, Clone, Default)]
pub(super) struct TypeFacts {
    /// Type -> the traits it has an `impl` of; trait -> the traits it requires.
    traits: BTreeMap<String, BTreeSet<String>>,
    /// `Enum::Variant` -> the fields (`0`, `1` of a tuple variant). None where two enums of one name differ in it.
    /// `Name`: the fields of a struct a dependency declares (the analyzer keeps those of the program's own).
    held: BTreeMap<String, Option<Vec<(String, Type)>>>,
}

impl TypeFacts {
    pub(super) fn record_trait_of(&mut self, ty: &str, trait_name: &str) {
        let of = self.traits.entry(leaf(ty).to_string()).or_default();
        of.insert(leaf(trait_name).to_string());
    }

    pub(super) fn record_held(&mut self, key: String, held: Option<Vec<(String, Type)>>) {
        let known = self.held.entry(key).or_insert_with(|| held.clone());
        if *known != held {
            *known = None;
        }
    }

    /// What `item` itself declares; the items of a nested module are recorded one by one.
    pub(super) fn record(&mut self, item: &Item<'_>) {
        match item {
            Item::Impl { block, .. } => {
                let of = block.trait_name.iter();
                of.for_each(|t| self.record_trait_of(&block.type_name, t));
            }
            Item::Trait { decl, .. } => {
                let required = decl.supertraits.iter();
                required.for_each(|t| self.record_trait_of(&decl.name, t));
            }
            Item::Enum { decl, .. } => {
                for v in &decl.variants {
                    let held = match &v.data {
                        EnumVariantData::Unit => Vec::new(),
                        EnumVariantData::Tuple(types) => {
                            let placed = types.iter().enumerate();
                            placed.map(|(i, t)| (i.to_string(), t.clone())).collect()
                        }
                        EnumVariantData::Struct(fields) => fields.clone(),
                    };
                    self.record_held(format!("{}::{}", decl.name, v.name), Some(held));
                }
            }
            _ => {}
        }
    }

    pub(super) fn merge_from(&mut self, other: &Self) {
        for (ty, traits) in &other.traits {
            let own = self.traits.entry(ty.clone()).or_default();
            own.extend(traits.iter().cloned());
        }
        for (key, held) in &other.held {
            self.record_held(key.clone(), held.clone());
        }
    }

    pub(super) fn traits_of(&self, ty: &str) -> Option<&BTreeSet<String>> {
        self.traits.get(ty)
    }

    /// The type of `field` of the variant at `path` (`shapes::Shape::Big`).
    pub(super) fn variant_field(&self, path: &str, field: &str) -> Option<&Type> {
        self.held_at(&variant_key(path)?, field)
    }

    /// The type of `field` of what is recorded as `key`.
    pub(super) fn held_at(&self, key: &str, field: &str) -> Option<&Type> {
        let named = self.held.get(key)?.as_ref()?;
        named.iter().find(|(name, _)| name == field).map(|(_, t)| t)
    }

    /// `path` names a variant.
    pub(super) fn is_variant(&self, path: &str) -> bool {
        variant_key(path).is_some_and(|key| self.held.contains_key(&key))
    }
}

/// `Shape::Big` of `shapes::Shape::Big`.
fn variant_key(path: &str) -> Option<String> {
    let (owner, variant) = path.rsplit_once("::")?;
    Some(format!("{}::{variant}", leaf(owner)))
}
