//! Names the language provides without an import: the one list the checker, the resolver, the interpreter and the Rust
//! backend read. Data only; no per-name behavior.
//!
//! A program that declares one of the always-available names ([`always_available`]) gets its own declaration, in every
//! engine, and the warning W0022. Making one more name always available therefore makes every program that declares it warn.
//!
//! The built-in functions are the entries of `intrinsics::Intrinsic`, and the test assertions those of
//! `stdlib_surface::test_asserts`; neither is repeated here.

use super::lookup::Ns;
use crate::intrinsics::Intrinsic;
use crate::stdlib_surface::test_asserts;

/// How a program gets at a name of the lists below, and which Rust module declares the always-available ones.
#[derive(Clone, Copy, PartialEq)]
enum Use {
    /// Without an import, in every engine: `std::prelude::v1` declares it.
    Always,
    /// Without an import, in every engine; the generated Rust imports it from `std::collections`.
    AlwaysCollection,
    /// Without an import, in every engine: a macro in the generated Rust.
    AlwaysMacro,
    /// `wj check` and the interpreter accept it without an import and a build does not. A program that declares it
    /// replaces nothing, so there is no warning.
    BuildWantsImport,
    /// The resolver takes the name for the language's when the program declares none: `string` in its Rust spelling,
    /// more std types, the built-in traits and the primitives.
    Assumed,
}
use Use::{Always, AlwaysCollection, AlwaysMacro, Assumed, BuildWantsImport};

/// The names of the value namespace that are neither an intrinsic nor a test assertion: the constructors, two functions,
/// and the second spelling of `debug`.
const PRELUDE_VALUES: &[(&str, Use)] = &[
    ("Some", Always),
    ("None", Always),
    ("Ok", Always),
    ("Err", Always),
    ("drop", Always),
    ("unimplemented", AlwaysMacro),
    ("dbg", AlwaysMacro),
];

/// The names of the type namespace.
const PRELUDE_TYPES: &[(&str, Use)] = &[
    ("Vec", Always),
    ("Option", Always),
    ("Result", Always),
    ("Box", Always),
    ("HashMap", AlwaysCollection),
    ("HashSet", AlwaysCollection),
    ("BTreeMap", BuildWantsImport),
    ("BTreeSet", BuildWantsImport),
    ("VecDeque", BuildWantsImport),
    ("Rc", BuildWantsImport),
    ("Arc", BuildWantsImport),
    ("RefCell", BuildWantsImport),
    ("Mutex", BuildWantsImport),
    ("Duration", BuildWantsImport),
    ("Instant", BuildWantsImport),
    ("String", Assumed),
    ("BinaryHeap", Assumed),
    ("Cell", Assumed),
    ("RwLock", Assumed),
    ("Default", Assumed),
    ("From", Assumed),
    ("Into", Assumed),
    ("Iterator", Assumed),
    ("ToString", Assumed),
    ("Clone", Assumed),
    ("PartialEq", Assumed),
    ("PartialOrd", Assumed),
    ("Ord", Assumed),
    ("Eq", Assumed),
    ("AsRef", Assumed),
    ("TryFrom", Assumed),
    ("TryInto", Assumed),
    ("FromStr", Assumed),
    ("IntoIterator", Assumed),
    ("i8", Assumed),
    ("i16", Assumed),
    ("i32", Assumed),
    ("i64", Assumed),
    ("i128", Assumed),
    ("isize", Assumed),
    ("u8", Assumed),
    ("u16", Assumed),
    ("u32", Assumed),
    ("u64", Assumed),
    ("u128", Assumed),
    ("usize", Assumed),
    ("f32", Assumed),
    ("f64", Assumed),
    ("bool", Assumed),
    ("char", Assumed),
    ("str", Assumed),
    ("int", Assumed),
    ("uint", Assumed),
    ("float", Assumed),
    ("string", Assumed),
];

impl Use {
    fn needs_no_import(self) -> bool {
        matches!(self, Always | AlwaysCollection | AlwaysMacro)
    }
}

fn listed(name: &str, ns: Ns) -> Option<Use> {
    list(ns).iter().find(|(n, _)| *n == name).map(|(_, u)| *u)
}

fn list(ns: Ns) -> &'static [(&'static str, Use)] {
    match ns {
        Ns::Type => PRELUDE_TYPES,
        Ns::Value => PRELUDE_VALUES,
    }
}

/// The built-in functions a plain call names. `vec` is not one: only the literal `vec![..]` is built in.
fn built_in_functions() -> impl Iterator<Item = &'static str> {
    Intrinsic::ALL
        .into_iter()
        .filter(|i| !i.makes_list())
        .map(Intrinsic::call_name)
}

/// Every name a program uses without an import, by namespace.
pub fn always_available(ns: Ns) -> Vec<&'static str> {
    let listed = list(ns)
        .iter()
        .filter(|(_, u)| u.needs_no_import())
        .map(|(name, _)| *name);
    match ns {
        Ns::Type => listed.collect(),
        Ns::Value => built_in_functions()
            .chain(test_asserts::RUNTIME_FUNCTIONS.iter().copied())
            .chain(listed)
            .collect(),
    }
}

/// Does a program use `name` without an import, in every engine?
pub fn is_always_available(name: &str, ns: Ns) -> bool {
    let of_registry =
        || test_asserts::is_runtime_function(name) || built_in_functions().any(|n| n == name);
    listed(name, ns).is_some_and(Use::needs_no_import) || (ns == Ns::Value && of_registry())
}

/// The path of the Rust item the always-available `name` stands for; `None` for a macro.
pub fn rust_path(name: &str, ns: Ns) -> Option<String> {
    match listed(name, ns)? {
        Always => Some(format!("std::prelude::v1::{name}")),
        AlwaysCollection => Some(format!("std::collections::{name}")),
        AlwaysMacro | BuildWantsImport | Assumed => None,
    }
}

/// A value name a `*` import of a module outside the program never takes. `debug` is the exception among the
/// always-available ones: `use std::log::*` brings in that module's own `debug` (ADR-0014).
pub(super) fn is_prelude_value(name: &str) -> bool {
    is_always_available(name, Ns::Value) && name != Intrinsic::Debug.call_name()
}

/// A type name the language provides when the program declares none.
pub fn is_prelude_type(name: &str) -> bool {
    listed(name, Ns::Type).is_some()
}

/// A std type `wj check` accepts by its bare name, whether or not the program imports it.
pub fn is_type_checked_without_import(name: &str) -> bool {
    listed(name, Ns::Type).is_some_and(|u| u != Assumed)
}

/// What a prelude value gives when called: its declaration, as data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreludeResult {
    Result,
    Option,
    /// Does not return (`panic`, `todo`, ..).
    Never,
    String,
    Unit,
}

/// The declared result of each callable prelude value. A name not listed here declares nothing.
pub const PRELUDE_RESULTS: &[(&str, PreludeResult)] = &[
    ("Ok", PreludeResult::Result),
    ("Err", PreludeResult::Result),
    ("Some", PreludeResult::Option),
    ("None", PreludeResult::Option),
    ("panic", PreludeResult::Never),
    ("todo", PreludeResult::Never),
    ("unimplemented", PreludeResult::Never),
    ("unreachable", PreludeResult::Never),
    ("format", PreludeResult::String),
    ("print", PreludeResult::Unit),
    ("println", PreludeResult::Unit),
    ("eprint", PreludeResult::Unit),
    ("eprintln", PreludeResult::Unit),
    ("drop", PreludeResult::Unit),
    ("assert", PreludeResult::Unit),
    ("assert_eq", PreludeResult::Unit),
    ("assert_ne", PreludeResult::Unit),
    ("assert_gt", PreludeResult::Unit),
    ("assert_lt", PreludeResult::Unit),
    ("assert_ge", PreludeResult::Unit),
    ("assert_le", PreludeResult::Unit),
    ("assert_approx_eq", PreludeResult::Unit),
    ("assert_in_range", PreludeResult::Unit),
    ("assert_some", PreludeResult::Unit),
    ("assert_none", PreludeResult::Unit),
    ("assert_ok", PreludeResult::Unit),
    ("assert_err", PreludeResult::Unit),
    ("assert_contains", PreludeResult::Unit),
    ("assert_starts_with", PreludeResult::Unit),
    ("assert_ends_with", PreludeResult::Unit),
    ("assert_empty", PreludeResult::Unit),
    ("assert_not_empty", PreludeResult::Unit),
    ("assert_length", PreludeResult::Unit),
];

/// The declared result of the prelude value `name`, when the prelude declares one.
pub fn prelude_result(name: &str) -> Option<PreludeResult> {
    PRELUDE_RESULTS
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, r)| *r)
}
