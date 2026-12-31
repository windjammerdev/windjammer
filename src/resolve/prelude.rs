//! Names the language/runtime provides without an import. Data only; no per-name behavior.

/// Value-namespace prelude items (constructors usable as `Some(x)`).
pub const PRELUDE_VALUES: &[&str] = &[
    "Some",
    "None",
    "Ok",
    "Err",
    "drop",
    // Macro-like built-ins and the test-assertion runtime API.
    "format",
    "print",
    "println",
    "eprint",
    "eprintln",
    "panic",
    "todo",
    "unimplemented",
    "unreachable",
    "dbg",
    "assert",
    "assert_eq",
    "assert_ne",
    "assert_gt",
    "assert_lt",
    "assert_ge",
    "assert_le",
    "assert_approx_eq",
    "assert_in_range",
    "assert_some",
    "assert_none",
    "assert_ok",
    "assert_err",
    "assert_contains",
    "assert_starts_with",
    "assert_ends_with",
    "assert_empty",
    "assert_not_empty",
    "assert_length",
];

/// Type-namespace prelude items and primitives (`Vec::new`, `i32::from`).
pub const PRELUDE_TYPES: &[&str] = &[
    "Vec",
    "String",
    "Option",
    "Result",
    "Box",
    "HashMap",
    "HashSet",
    "BTreeMap",
    "BTreeSet",
    "VecDeque",
    "BinaryHeap",
    "Rc",
    "Arc",
    "RefCell",
    "Cell",
    "Mutex",
    "RwLock",
    "Duration",
    "Instant",
    "Default",
    "From",
    "Into",
    "Iterator",
    "ToString",
    "Clone",
    "PartialEq",
    "PartialOrd",
    "Ord",
    "Eq",
    "AsRef",
    "TryFrom",
    "TryInto",
    "FromStr",
    "IntoIterator",
    "i8",
    "i16",
    "i32",
    "i64",
    "i128",
    "isize",
    "u8",
    "u16",
    "u32",
    "u64",
    "u128",
    "usize",
    "f32",
    "f64",
    "bool",
    "char",
    "str",
    "int",
    "uint",
    "float",
    "string",
];

pub fn is_prelude_value(name: &str) -> bool {
    PRELUDE_VALUES.contains(&name)
}

pub fn is_prelude_type(name: &str) -> bool {
    PRELUDE_TYPES.contains(&name)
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
