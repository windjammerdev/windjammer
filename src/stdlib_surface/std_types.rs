//! The types of std that the compiler decides on, one value each. A program may declare a type of any of these names, so
//! the name alone never says which of the two is meant: `resolve::TypeNames` answers that from the declarations and
//! imports in scope, and whoever has a [`StdType`] in hand compares the value, never the spelling.

use super::std_functions::wrapped_type;

/// Declares [`StdType`]: each type once, under the module that declares it.
macro_rules! std_types {
    ($($module:literal { $($name:ident),+ $(,)? })+) => {
        /// A type of std.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub enum StdType {
            $($($name,)+)+
        }

        impl StdType {
            pub const ALL: &'static [StdType] = &[$($(StdType::$name,)+)+];

            /// The type's name, which std's own import gives it (`use std::map::Map`).
            pub fn name(self) -> &'static str {
                match self {
                    $($(StdType::$name => stringify!($name),)+)+
                }
            }

            /// The type's path in std: `std::map::Map`.
            pub fn path(self) -> &'static str {
                match self {
                    $($(StdType::$name => concat!($module, "::", stringify!($name)),)+)+
                }
            }
        }
    };
}

std_types! {
    "std::map" { Map, OrderedMap, OrderedSet, SlotMap, ConcurrentMap }
    "std::collections" { HashMap, HashSet, BTreeMap, BTreeSet, VecDeque }
    "std::vec" { Vec }
    "std::boxed" { Box }
    "std::rc" { Rc }
    "std::borrow" { Cow }
    "std::option" { Option }
    "std::result" { Result }
    "std::cmp" { Ordering }
    "std::sync" { Arc, Mutex, RwLock }
}

impl StdType {
    /// The type `name` spells, where `name` is known to be std's.
    pub fn from_name(name: &str) -> Option<StdType> {
        StdType::ALL.iter().copied().find(|t| t.name() == name)
    }

    /// The type a full path names (`std::map::Map`); `core` and `alloc` are std by another name.
    pub fn from_path(path: &str) -> Option<StdType> {
        let (root, rest) = path.split_once("::")?;
        let same = |t: &StdType| {
            t.path()
                .split_once("::")
                .is_some_and(|(_, own)| own == rest)
        };
        let of_std = matches!(root, "std" | "core" | "alloc");
        StdType::ALL.iter().copied().find(|t| of_std && same(t))
    }

    /// The Rust type that std declares this one as a wrapper of (`Map` of `std::collections::HashMap`); `None` for a type
    /// that Rust has itself.
    pub fn wraps(self) -> Option<&'static str> {
        wrapped_type(self.path())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_type_is_declared_once_and_found_by_its_name_and_its_path() {
        let mut seen = std::collections::HashSet::new();
        for &t in StdType::ALL {
            assert!(seen.insert(t.name()), "{} is declared twice", t.name());
            assert_eq!(StdType::from_name(t.name()), Some(t));
            assert_eq!(StdType::from_path(t.path()), Some(t));
        }
        assert_eq!(StdType::from_name("Table"), None);
    }

    #[test]
    fn a_path_names_a_type_only_where_std_has_it() {
        assert_eq!(
            StdType::from_path("core::option::Option"),
            Some(StdType::Option)
        );
        for path in [
            "std::fmt::Result",
            "app::map::Map",
            "map::Map",
            "Map",
            "std::Map",
        ] {
            assert_eq!(StdType::from_path(path), None, "{path}");
        }
    }

    /// The Rust type comes from the declaration in `std/map.wj`; a type that Rust has wraps nothing.
    #[test]
    fn a_wrapper_says_what_it_wraps() {
        assert_eq!(StdType::Map.wraps(), Some("std::collections::HashMap"));
        assert_eq!(
            StdType::OrderedMap.wraps(),
            Some("std::collections::BTreeMap")
        );
        assert_eq!(StdType::HashMap.wraps(), None);
        let wrappers = StdType::ALL.iter().filter(|t| t.wraps().is_some()).count();
        assert_eq!(
            wrappers,
            super::super::std_functions::STD_WRAPPED_TYPES.len(),
            "every wrapper std declares is a StdType"
        );
    }
}
