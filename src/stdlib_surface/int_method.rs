//! Typed ids of the integer methods (`IntMethod`).
//!
//! Every method that `trait Integer` of `std/rust_core.wji` declares with a receiver (`pow`, `wrapping_add`) is one
//! variant of the generated enum in `int_method_id.rs`. Code that has an answer per method matches the ids without a
//! `_` arm, so a method added to the declaration does not compile until it has one, and a removed one does not either.

/// The enum and its lookup from one row per method (`WrappingAdd "wrapping_add"`), sorted by name.
macro_rules! int_method_ids {
    ($($id:ident $name:literal,)*) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum IntMethod {
            $($id,)*
        }

        impl IntMethod {
            /// Every id, in name order.
            pub const ALL: &'static [IntMethod] = &[$(IntMethod::$id,)*];

            /// The declared method called `name`; `None` when `trait Integer` declares none.
            pub fn declared(name: &str) -> Option<IntMethod> {
                match name {
                    $($name => Some(IntMethod::$id),)*
                    _ => None,
                }
            }

            /// The names, in the order of the ids.
            pub(super) const NAMES: &'static [&'static str] = &[$($name,)*];
        }
    };
}

#[path = "int_method_id.rs"]
mod generated;

pub use generated::IntMethod;

impl IntMethod {
    /// The name a program writes (`wrapping_add`).
    pub fn name(self) -> &'static str {
        IntMethod::NAMES[self as usize]
    }
}

#[cfg(test)]
mod tests {
    use super::IntMethod;

    #[test]
    fn a_name_finds_its_id_and_an_undeclared_one_finds_none() {
        assert!(
            IntMethod::ALL.windows(2).all(|w| w[0].name() < w[1].name()),
            "sorted, no name twice"
        );
        for id in IntMethod::ALL {
            assert_eq!(IntMethod::declared(id.name()), Some(*id));
        }
        assert_eq!(IntMethod::declared("wrapping_ad"), None);
        assert_eq!(IntMethod::declared("sqrt"), None, "a float's method");
    }
}
