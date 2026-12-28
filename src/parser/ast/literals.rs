// Literals - Literal value types for Windjammer

#[derive(Clone, PartialEq)]
pub enum Literal {
    Int(i64),
    IntSuffixed(i64, std::string::String), // 0u32, 100_000usize
    Wide(u128),                            // above u64::MAX; u128 or i128 by declared-width context
    Float(f64),
    String(String),
    Char(char),
    Bool(bool),
}

// Derived `Debug`, except that a float prints exactly when `source_map::span_free_debug` asks (its precision would
// round it otherwise, and two sources differing in a float's last digits would print the same).
impl std::fmt::Debug for Literal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Literal::Int(v) => f.debug_tuple("Int").field(v).finish(),
            Literal::IntSuffixed(v, suffix) => f.debug_tuple("IntSuffixed").field(v).field(suffix).finish(),
            Literal::Wide(v) => f.debug_tuple("Wide").field(v).finish(),
            Literal::Float(v) if f.precision() == Some(crate::source_map::SPAN_FREE_PRECISION) => {
                f.debug_tuple("Float").field(&format_args!("{v:?}")).finish()
            }
            Literal::Float(v) => f.debug_tuple("Float").field(v).finish(),
            Literal::String(v) => f.debug_tuple("String").field(v).finish(),
            Literal::Char(v) => f.debug_tuple("Char").field(v).finish(),
            Literal::Bool(v) => f.debug_tuple("Bool").field(v).finish(),
        }
    }
}

// Manual Eq implementation (treats NaN == NaN for hashing purposes)
impl Eq for Literal {}

// MacroDelimiter for macro invocations
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MacroDelimiter {
    Parens,   // println!()
    Brackets, // vec![]
    Braces,   // macro_name!{}
}
