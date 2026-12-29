//! What a file's own declarations say of its calls: which name a local value (`let join = |a, b| ..; join(x, y)`, a
//! `fn(..)` parameter `f` called as `f(x)`), and which program type each method call's receiver has.

use super::{CoreTypes, OpenTy, ParsedFile, ReceiverTy, ResolvedProgram};
use crate::parser::ast::core::{Expression, Program};
use crate::parser::Type;
use std::collections::{HashMap, HashSet};

/// The declared facts of the calls in one file, by expression identity (the expression's address).
#[derive(Debug, Default)]
pub struct CallFacts {
    /// Callees whose name a parameter or a local binding shadows: the call goes to that value and to no declared
    /// function, whatever functions share the name.
    pub local_callees: HashSet<usize>,
    /// Method receivers that are values (never a module, `strings.len(x)`), with the type of each where the
    /// declarations fix it.
    pub receivers: HashMap<usize, Option<ReceiverType>>,
}

/// The declared type of a receiver, as far as one file says it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReceiverType {
    /// The type's own name, wherever it is declared.
    Named(String),
    /// A type of the language or of std.
    Core(Type),
    /// What a declaration of another file says.
    Open(OpenTy),
}

impl CallFacts {
    /// `callee(..)` calls a parameter or a local value, not a declared function.
    pub fn is_local_callee(&self, callee: &Expression<'_>) -> bool {
        self.local_callees
            .contains(&(callee as *const Expression<'_> as usize))
    }
}

impl ResolvedProgram<'_> {
    fn receiver_type(&self, ty: &ReceiverTy) -> ReceiverType {
        match ty {
            ReceiverTy::Def(d) | ReceiverTy::Trait(d) => {
                ReceiverType::Named(self.defs().get(*d).name.clone())
            }
            ReceiverTy::Core(t) => ReceiverType::Core(t.clone()),
            ReceiverTy::Open(OpenTy::Named(name)) => ReceiverType::Named(name.clone()),
            ReceiverTy::Open(way) => ReceiverType::Open(way.clone()),
        }
    }

    pub fn call_facts(&self) -> CallFacts {
        CallFacts {
            local_callees: self
                .calls
                .iter()
                .filter(|c| c.calls_value)
                .map(|c| c.callee_key.0)
                .collect(),
            receivers: self
                .calls
                .iter()
                .filter_map(|c| c.receiver.as_ref())
                .map(|(e, ty)| (e.0, ty.as_ref().map(|ty| self.receiver_type(ty))))
                .collect(),
        }
    }
}

/// [`ResolvedProgram::call_facts`] of one file on its own: a type another file declares is known by the way to it. `core`
/// says what std declares of the core types.
pub fn call_facts(program: &Program<'_>, core: &dyn CoreTypes) -> CallFacts {
    let file = ParsedFile::new(Vec::new(), std::path::PathBuf::new(), program);
    super::resolve_program_script(&[file], &[], None, false, core).call_facts()
}
