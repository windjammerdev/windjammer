//! Typed ids of the methods that `std/rust_core.wji` declares on the built-in containers (`VecMethod`, `MapMethod`,
//! `StringMethod`).
//!
//! Every method that `trait Vec`, `trait HashMap` or `trait String` declares with a receiver is one variant of the
//! enum of its type, generated into `core_method_id.rs`. A fast path that stands in for one declared method names the
//! id (`VecMethod::Push`): an id whose declaration is gone does not compile, and a name the type does not declare has
//! no id. The enum says which type the method belongs to; the fast path still has to know that its receiver is one.

/// The ids of one type's declared methods.
pub trait MethodId: Copy + PartialEq + 'static {
    /// Every id with the name a program writes, sorted by name.
    const ROWS: &'static [(Self, &'static str)];
}

/// The declared method of `T`'s type called `name`; `None` when the type declares none.
pub fn declared_method<T: MethodId>(name: &str) -> Option<T> {
    let at = T::ROWS.binary_search_by_key(&name, |row| row.1).ok()?;
    Some(T::ROWS[at].0)
}

/// Is `name` the declared method `id`?
pub fn is_method<T: MethodId>(name: &str, id: T) -> bool {
    declared_method::<T>(name) == Some(id)
}

/// One enum per type from one row per method (`PushStr "push_str"`), sorted by name.
macro_rules! core_method_ids {
    ($($(#[$doc:meta])* $of:ident { $($id:ident $name:literal,)* })*) => {
        $(
            $(#[$doc])*
            #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
            pub enum $of {
                $($id,)*
            }

            impl super::MethodId for $of {
                const ROWS: &'static [(Self, &'static str)] = &[$(($of::$id, $name),)*];
            }
        )*
    };
}

#[path = "core_method_id.rs"]
mod generated;

pub use generated::{MapMethod, StringMethod, VecMethod};

#[cfg(test)]
mod tests {
    use super::{declared_method, is_method, MapMethod, MethodId, StringMethod, VecMethod};

    fn round_trip<T: MethodId + std::fmt::Debug>() {
        assert!(!T::ROWS.is_empty());
        assert!(
            T::ROWS.windows(2).all(|w| w[0].1 < w[1].1),
            "sorted, no name twice"
        );
        for (id, name) in T::ROWS {
            assert_eq!(declared_method::<T>(name), Some(*id));
        }
    }

    #[test]
    fn a_name_finds_its_id_and_an_undeclared_one_finds_none() {
        round_trip::<VecMethod>();
        round_trip::<MapMethod>();
        round_trip::<StringMethod>();
        assert!(is_method("push", VecMethod::Push) && !is_method("pop", VecMethod::Push));
        assert_eq!(
            declared_method::<VecMethod>("push_str"),
            None,
            "a string's method"
        );
        assert_eq!(
            declared_method::<MapMethod>("push"),
            None,
            "a list's method"
        );
        assert_eq!(declared_method::<StringMethod>("push_st"), None);
    }
}
