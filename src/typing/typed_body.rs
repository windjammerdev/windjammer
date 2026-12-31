//! What the typed IR records: for every expression of a body its static type and, for a read of a place, what the read
//! does to the value; and what it is told before it starts ([`Solved`], [`ParamUses`]). Data only, no rule.

use super::value_type::ValueType;
use crate::parser::ast::core::Expression;
use crate::parser::ast::types::SourceLocation;
use std::collections::{BTreeMap, BTreeSet};

/// What a read does to the value it names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Use {
    Shared,
    Changed,
    Moved,
    Copied,
}

/// Where a NUM-USIZE-TO-INT conversion goes: the expression's source position and its kind (a
/// binary expression and the token after it can share a position). A binary expression has the position after its last
/// operand, which `a - b / 2` shares with `b / 2`: its first operand's position tells the two apart.
pub type ConversionKey = (usize, usize, u8, (usize, usize));

/// Key of an expression that may carry a conversion (`None` without a position).
pub fn conversion_key(e: &Expression<'_>) -> Option<ConversionKey> {
    use Expression as E;
    let kind = match e {
        E::Identifier { .. } => 1,
        E::Binary { .. } => 2,
        E::MethodCall { .. } => 3,
        E::Call { .. } => 4,
        E::Index { .. } => 5,
        E::FieldAccess { .. } => 6,
        _ => 0,
    };
    let mut first = e;
    while let E::Binary { left, .. } = first {
        first = left;
    }
    let start = if kind == 2 {
        first.location()?
    } else {
        e.location()?
    };
    let l = e.location()?;
    Some((l.line, l.column, kind, (start.line, start.column)))
}

/// What the numeric solver and the ownership passes decided about one function, in value terms. A key is a source
/// position (line, column); `copies` and `last_reads` hold node identities.
#[derive(Debug, Default)]
pub struct Solved {
    pub literals: BTreeMap<(usize, usize), ValueType>,
    pub locals: BTreeMap<String, ValueType>,
    pub reads: BTreeMap<(usize, usize), ValueType>,
    /// Index values (`len()`) of another width: where they are made, and that width.
    pub index_sources: BTreeMap<(usize, usize), ValueType>,
    /// Index values stored at another width: the expression, and the width the conversion gives.
    pub conversions: BTreeMap<ConversionKey, ValueType>,
    /// The parameters the function shares or changes, and leaves with the caller.
    pub kept_by_caller: BTreeSet<String>,
    pub copies: BTreeSet<usize>,
    pub last_reads: BTreeSet<usize>,
}

/// What each function does to its parameters (`Shared`, `Changed`, or `Moved` when it keeps the value), by position,
/// a method's receiver first. Keyed `name` or `Type::name`.
pub type ParamUses = BTreeMap<String, Vec<Use>>;

#[derive(Debug, Clone)]
pub struct TypedExpr {
    /// The expression form, for the ratchet's report.
    pub form: &'static str,
    pub location: SourceLocation,
    pub ty: ValueType,
    /// The width the value is converted to where it is used, when that is not its own.
    pub converted_to: Option<ValueType>,
    /// `None` for a value that is not a read of a place, and where the callee is not known.
    pub usage: Option<Use>,
}

/// A closure gives a value of another type than its place declares (`|n| "x"` for a `fn(int) -> int`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WrongResult {
    /// The node of the value.
    pub value: usize,
    pub declared: ValueType,
    pub found: ValueType,
}

/// The typed expressions of a function body, by node identity.
pub type TypedBody = BTreeMap<usize, TypedExpr>;

pub fn node_id(e: &Expression<'_>) -> usize {
    e as *const Expression<'_> as *const () as usize
}

/// The name of an expression's form.
pub(super) fn form(e: &Expression<'_>) -> &'static str {
    match e {
        Expression::Literal { .. } => "literal",
        Expression::Identifier { .. } => "name",
        Expression::Binary { .. } => "binary",
        Expression::Unary { .. } => "unary",
        Expression::Call { .. } => "call",
        Expression::MethodCall { .. } => "method call",
        Expression::FieldAccess { .. } => "field",
        Expression::StructLiteral { .. } => "struct",
        Expression::MapLiteral { .. } => "map",
        Expression::Range { .. } => "range",
        Expression::Closure { .. } => "closure",
        Expression::Cast { .. } => "cast",
        Expression::Index { .. } => "index",
        Expression::Tuple { .. } => "tuple",
        Expression::Array { .. } => "list",
        Expression::MacroInvocation { .. } => "built-in",
        Expression::TryOp { .. } => "try",
        Expression::Await { .. } => "await",
        Expression::AsyncCall { .. } => "async",
        Expression::SpawnCall { .. } => "spawn",
        Expression::Scope { .. } => "scope",
        Expression::Select { .. } => "select",
        Expression::Block { .. } => "block",
    }
}
