//! Typed ids of the standard-library functions (`StdFnId`).
//!
//! Every function a std module provides (`fs::read_to_string`, `TcpStream::connect`, `min`) is one variant of the
//! generated enum in `std_fn_id.rs`. Code that names a std function names its id, never a spelling, so a misspelled
//! or removed function is a compile error instead of a row that silently never matches.

/// The enum and its paths from one row per function (`FsRead "fs::read"`).
macro_rules! std_fn_ids {
    ($($id:ident $path:literal,)*) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum StdFnId {
            $($id,)*
        }

        impl StdFnId {
            /// Every id, in path order.
            pub const ALL: &'static [StdFnId] = &[$(StdFnId::$id,)*];

            /// The canonical path (`fs::read_to_string`).
            pub fn path(self) -> &'static str {
                match self {
                    $(StdFnId::$id => $path,)*
                }
            }
        }
    };
}

#[path = "std_fn_id.rs"]
mod generated;

pub use generated::StdFnId;

impl StdFnId {
    /// The name a program writes after the module (`sqrt` for `math::sqrt`), as argument errors quote it.
    pub fn name(self) -> &'static str {
        let path = self.path();
        path.rsplit_once("::").map_or(path, |(_, name)| name)
    }
}

#[cfg(test)]
mod tests {
    use super::StdFnId;

    #[test]
    fn paths_are_sorted_and_unique() {
        let paths: Vec<&str> = StdFnId::ALL.iter().map(|id| id.path()).collect();
        assert!(
            paths.windows(2).all(|w| w[0] < w[1]),
            "one id per path, sorted"
        );
    }

    #[test]
    fn a_name_is_the_last_segment_of_the_path() {
        assert_eq!(StdFnId::MathSqrt.name(), "sqrt");
        assert_eq!(StdFnId::ThreadBuilderNew.name(), "new");
        assert_eq!(StdFnId::Min.name(), "min");
    }
}
