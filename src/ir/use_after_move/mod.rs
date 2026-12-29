//! Reads of a value after it was moved, decided from the IR (WJ0007; ADR-0017 `consumed`, ADR-0030).
//!
//! Three facts meet here, and none of them is a target's spelling:
//! - **consumed**: the use passes the value on ([`facts::Facts`]): an argument or a receiver whose mode the solver made
//!   owned, a `let` or an assignment, an element of a list, tuple, struct or variant;
//! - **copied or moved**: a value that can be copied is copied where it is read again (CLONE-USE-AFTER-MOVE), so only a
//!   value that cannot be copied (it holds a channel end, a handle, a trait object) is moved. One place never copies:
//!   an element of the list written in a `for` header (MOVE-LOOP-LIST);
//! - **read again**: some path leads from the move to a read of the same binding with no new value in between
//!   ([`walk`]). `liveness::read_after` answers the cautious question ("may be read again, so copy it"): it ignores a
//!   `return` or `break` behind the move and binds by name. A refusal needs the exact one.
//!
//! A type or a callee the file does not declare is not judged.

mod facts;
mod types;
mod walk;

pub use facts::Facts;

use crate::parser::ast::core::{Expression, Statement};

/// How a use takes the value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Taken {
    /// `v.m()` where `Type::m` owns its receiver.
    Receiver { method: String },
    /// `f(v)`, `x.m(v)` where the parameter owns its argument.
    Argument { callee: String },
    /// `let to = v`.
    Let { to: String },
    /// `to = v`.
    Assigned { to: String },
    /// An element of a value being built: `[v]`, `(v, 1)`, `Pair { a: v }`, `Some(v)`.
    Element { of: Whole },
    /// An element of the list in a `for` header: `for x in [v, w]`.
    LoopList,
}

/// The value an element becomes a part of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Whole {
    List,
    Tuple,
    Map,
    /// A struct or a variant, by the name it is written with.
    Named(String),
}

/// One move that is followed by a read of the moved value.
#[derive(Debug, Clone)]
pub struct MovedThenRead<'a, 'ast> {
    /// The binding.
    pub var: String,
    /// The field path moved out of it (`["chan"]` for `let c = v.chan`); empty when `v` moved whole.
    pub path: Vec<String>,
    pub how: Taken,
    /// The moved expression, and the call it is the receiver or an argument of.
    pub at: &'a Expression<'ast>,
    pub call: Option<&'a Expression<'ast>>,
    /// The loop whose next turn reads the value, when no read follows in the same turn.
    pub again_in: Option<&'a Statement<'ast>>,
}

/// Every move of the file's functions that some later read makes wrong, in source order of the functions.
pub fn find<'a, 'ast>(facts: &'a Facts<'a, 'ast>) -> Vec<MovedThenRead<'a, 'ast>> {
    facts
        .functions()
        .flat_map(|f| walk::function(facts, f))
        .collect()
}
