//! The decorators the compiler itself gives a meaning to, each spelled once.
//!
//! A decorator on an item (`@derive(..)`, `@test`, `@export`) is a declaration by the user. The deciding layers
//! (analyzer, IR, codegen) ask `Decorator::is(DecoratorKind::X)` or match on `Decorator::kind()`; they never compare
//! the decorator's name with a string. Any other name (`@serde(..)`, `@inline`) has no kind and is passed through.
//!
//! The kinds themselves are declared in `crate::decorator_registry` (the support layer, below the parser); this
//! module ties them to the AST's `Decorator`.

use super::core::Decorator;
pub use crate::decorator_registry::{DecoratorKind, TestArgument};

impl Decorator<'_> {
    /// The kind this decorator declares, `None` for a name the compiler passes through.
    pub fn kind(&self) -> Option<DecoratorKind> {
        DecoratorKind::from_name(&self.name)
    }

    /// Is this the decorator `kind`?
    pub fn is(&self, kind: DecoratorKind) -> bool {
        self.name == kind.name()
    }
}

impl<'ast> Decorator<'ast> {
    /// The value written for a named argument of a test decorator (`@test(setup = open)`).
    pub fn argument(&self, name: TestArgument) -> Option<&'ast super::core::Expression<'ast>> {
        self.arguments
            .iter()
            .rev()
            .find(|(key, _)| TestArgument::from_name(key) == Some(name))
            .map(|(_, value)| *value)
    }
}

impl Decorator<'_> {
    /// The trait names this decorator lists (`@derive(Eq, (Ord, Hash))` gives `Eq`, `Ord`, `Hash`), appended to `out`.
    pub fn collect_trait_identifiers(&self, out: &mut Vec<String>) {
        fn walk(e: &super::core::Expression<'_>, out: &mut Vec<String>) {
            match e {
                super::core::Expression::Identifier { name, .. } => out.push(name.clone()),
                super::core::Expression::Tuple { elements, .. } => elements.iter().for_each(|x| walk(x, out)),
                _ => {}
            }
        }
        for (_key, expr) in &self.arguments {
            walk(expr, out);
        }
    }
}

impl DecoratorKind {
    /// The first decorator of this kind in `decorators`.
    pub fn find<'d, 'ast>(self, decorators: &'d [Decorator<'ast>]) -> Option<&'d Decorator<'ast>> {
        decorators.iter().find(|d| d.is(self))
    }

    /// Does `decorators` declare this kind?
    pub fn on(self, decorators: &[Decorator<'_>]) -> bool {
        self.find(decorators).is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_round_trips_through_its_name_and_names_are_unique() {
        let mut seen = std::collections::BTreeSet::new();
        for &kind in DecoratorKind::ALL {
            assert_eq!(DecoratorKind::from_name(kind.name()), Some(kind));
            assert!(seen.insert(kind.name()), "{} is declared twice", kind.name());
        }
    }

    #[test]
    fn a_passed_through_name_has_no_kind_and_matching_is_exact() {
        for name in ["serde", "inline", "Derive", "derive_more", "tests", ""] {
            assert_eq!(DecoratorKind::from_name(name), None, "{name}");
        }
        let d = Decorator { name: "derive".to_string(), arguments: Vec::new() };
        assert!(d.is(DecoratorKind::Derive) && !d.is(DecoratorKind::Auto));
        assert_eq!(d.kind(), Some(DecoratorKind::Derive));
        let ds = [Decorator { name: "serde".to_string(), arguments: Vec::new() }, d];
        assert!(DecoratorKind::Derive.on(&ds) && !DecoratorKind::Test.on(&ds));
        assert_eq!(DecoratorKind::Derive.find(&ds).map(|d| d.name.as_str()), Some("derive"));
    }

    /// Every built-in trait is declared once and found by its name, and Rust's path of it ends in that name.
    #[test]
    fn every_built_in_trait_has_one_name_and_its_path() {
        let mut seen = std::collections::HashSet::new();
        for &t in DerivableTrait::ALL {
            assert_eq!(DerivableTrait::from_name(t.name()), Some(t));
            assert!(
                t.rust_path().ends_with(&format!("::{}", t.name())),
                "{}",
                t.rust_path()
            );
            assert!(seen.insert(t.name()), "{} is declared twice", t.name());
        }
        assert_eq!(DerivableTrait::from_name("Shape"), None);
        assert_eq!(DerivableTrait::Add.rust_path(), "std::ops::Add");
        assert_eq!(DerivableTrait::Serialize.rust_path(), "serde::Serialize");
    }

    /// How a trait's methods take `self` in Rust: a trait is of one kind, `Iterator` alone reads and advances.
    #[test]
    fn a_built_in_trait_says_how_its_methods_take_self() {
        use DerivableTrait::*;
        let takes = |t: DerivableTrait| t.is_consuming_operator() || t.is_consuming_conversion();
        for t in [Add, Neg, Not, Shr, From, Into, TryFrom, TryInto] {
            assert!(
                takes(t) && !t.reads_receiver() && !t.may_write_receiver(),
                "{t:?}"
            );
        }
        for t in [Display, Debug, Clone, PartialEq, Hash, AsRef, Deref] {
            assert!(
                t.reads_receiver() && !takes(t) && !t.may_write_receiver(),
                "{t:?}"
            );
        }
        for t in [AddAssign, ShrAssign, Drop, Write, IndexMut, DerefMut] {
            assert!(
                t.may_write_receiver() && !takes(t) && !t.reads_receiver(),
                "{t:?}"
            );
        }
        assert_eq!(
            (
                Iterator.advancing_method(),
                DoubleEndedIterator.advancing_method()
            ),
            (Some("next"), Some("next_back"))
        );
        let by_reference: Vec<_> = DerivableTrait::ALL
            .iter()
            .filter(|t| t.compares_by_reference())
            .collect();
        assert_eq!(by_reference, [&PartialEq, &PartialOrd, &Ord]);
        let imported = DerivableTrait::ALL
            .iter()
            .filter(|t| t.needs_import())
            .count();
        assert_eq!(imported, 12 + 10 + 2);
        assert!(!Clone.needs_import() && !Serialize.needs_import());
    }
}

/// Declares [`DerivableTrait`]: each trait once, with the module that Rust declares it in.
macro_rules! builtin_traits {
    ($($module:literal { $($name:ident),+ $(,)? })+) => {
        /// A trait of Rust's std (or of serde) that the compiler itself decides on: the ones it derives, and the ones whose
        /// implementations and bounds it writes in a way of their own. A program may declare a trait of any of these names;
        /// which of the two a written name means is resolved by [`crate::resolve::TraitNames`], never by its spelling.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub enum DerivableTrait {
            $($($name,)+)+
        }

        impl DerivableTrait {
            pub const ALL: &'static [DerivableTrait] = &[$($(DerivableTrait::$name,)+)+];

            /// The trait's name: what `@derive(..)` and the emitted `#[derive(..)]` spell.
            pub fn name(self) -> &'static str {
                match self {
                    $($(DerivableTrait::$name => stringify!($name),)+)+
                }
            }

            /// The trait's path in Rust, which names it in every module, whatever the module declares.
            pub fn rust_path(self) -> &'static str {
                match self {
                    $($(DerivableTrait::$name => concat!($module, "::", stringify!($name)),)+)+
                }
            }
        }
    };
}

builtin_traits! {
    "std::fmt" { Debug, Display }
    "std::clone" { Clone }
    "std::marker" { Copy }
    "std::cmp" { PartialEq, Eq, PartialOrd, Ord }
    "std::hash" { Hash, Hasher }
    "std::default" { Default }
    "serde" { Serialize, Deserialize }
    "std::ops" {
        Drop, Neg, Not,
        Add, Sub, Mul, Div, Rem, BitAnd, BitOr, BitXor, Shl, Shr,
        AddAssign, SubAssign, MulAssign, DivAssign, RemAssign, BitAndAssign, BitOrAssign, BitXorAssign, ShlAssign, ShrAssign,
        Deref, DerefMut, IndexMut,
    }
    "std::convert" { From, Into, TryFrom, TryInto, AsRef }
    "std::iter" { Iterator, IntoIterator, DoubleEndedIterator, Extend }
    "std::io" { Read, Write }
}

impl DerivableTrait {
    /// The order the emitted `#[derive(..)]` lists its traits in.
    pub const DERIVE_ORDER: [DerivableTrait; 11] = [
        DerivableTrait::Debug,
        DerivableTrait::Clone,
        DerivableTrait::Copy,
        DerivableTrait::PartialEq,
        DerivableTrait::Eq,
        DerivableTrait::PartialOrd,
        DerivableTrait::Ord,
        DerivableTrait::Hash,
        DerivableTrait::Default,
        DerivableTrait::Serialize,
        DerivableTrait::Deserialize,
    ];

    /// The trait `name` spells, where `name` is known to be std's.
    pub fn from_name(name: &str) -> Option<DerivableTrait> {
        DerivableTrait::ALL
            .iter()
            .copied()
            .find(|t| t.name() == name)
    }

    /// An operator that takes its operands (`a + b`, `-a`): its one method takes `self`.
    pub fn is_consuming_operator(self) -> bool {
        use DerivableTrait::*;
        matches!(
            self,
            Add | Sub | Mul | Div | Rem | Neg | Not | BitAnd | BitOr | BitXor | Shl | Shr
        )
    }

    /// An operator that assigns (`a += b`): its one method takes `&mut self`.
    pub fn is_assigning_operator(self) -> bool {
        use DerivableTrait::*;
        matches!(
            self,
            AddAssign
                | SubAssign
                | MulAssign
                | DivAssign
                | RemAssign
                | BitAndAssign
                | BitOrAssign
                | BitXorAssign
                | ShlAssign
                | ShrAssign
        )
    }

    /// A conversion that takes the converted value.
    pub fn is_consuming_conversion(self) -> bool {
        use DerivableTrait::*;
        matches!(self, From | Into | TryFrom | TryInto)
    }

    /// A trait whose methods read `&self`.
    pub fn reads_receiver(self) -> bool {
        use DerivableTrait::*;
        matches!(
            self,
            Display
                | Debug
                | Hash
                | PartialEq
                | Eq
                | PartialOrd
                | Ord
                | Clone
                | Copy
                | Default
                | Iterator
                | IntoIterator
                | AsRef
                | Deref
        )
    }

    /// A trait with a method that may write through `&mut self`.
    pub fn may_write_receiver(self) -> bool {
        use DerivableTrait::*;
        self.is_assigning_operator()
            || matches!(
                self,
                Iterator
                    | DoubleEndedIterator
                    | Write
                    | Read
                    | Hasher
                    | Extend
                    | Drop
                    | IndexMut
                    | DerefMut
            )
    }

    /// The one method of an iterator that takes the next element out of it, whatever its body says.
    pub fn advancing_method(self) -> Option<&'static str> {
        match self {
            DerivableTrait::Iterator => Some("next"),
            DerivableTrait::DoubleEndedIterator => Some("next_back"),
            _ => None,
        }
    }

    /// A comparison: the other operand is `&Self`.
    pub fn compares_by_reference(self) -> bool {
        matches!(
            self,
            DerivableTrait::PartialEq | DerivableTrait::PartialOrd | DerivableTrait::Ord
        )
    }

    /// Is the trait in scope in generated Rust only after a `use` the backend writes (Rust's prelude has the others)?
    pub fn needs_import(self) -> bool {
        self.is_consuming_operator()
            || self.is_assigning_operator()
            || matches!(self, DerivableTrait::Display | DerivableTrait::Debug)
    }

    /// Does this list of trait names (from `@derive(..)` or an inferred set) contain the trait?
    pub fn listed_in(self, names: &[String]) -> bool {
        names.iter().any(|n| n == self.name())
    }

    /// Remove the trait from a list of trait names.
    pub fn remove_from(self, names: &mut Vec<String>) {
        names.retain(|n| n != self.name());
    }

    /// Append the trait's name to a list of trait names.
    pub fn push_onto(self, names: &mut Vec<String>) {
        names.push(self.name().to_string());
    }

    /// Does a `@derive(..)` among `decorators` list the trait (`@derive(Clone, Copy)`, `@derive((Clone, Copy))`)?
    pub fn derived_by(self, decorators: &[Decorator<'_>]) -> bool {
        let mut names = Vec::new();
        for d in decorators.iter().filter(|d| d.is(DecoratorKind::Derive)) {
            d.collect_trait_identifiers(&mut names);
        }
        self.listed_in(&names)
    }
}
