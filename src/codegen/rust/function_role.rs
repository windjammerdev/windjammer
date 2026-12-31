//! The role a function has in the program that declares it: where it starts, a test, or an ordinary function.
//!
//! The role is read from the declaration: what the function is declared in (the file, an inline module, a type), its
//! decorators, and the two rules the specification gives by name: a program starts at `fn main` of its entry file
//! (SPEC-ITEM-007), and a `test_*` function of a `*_test.wj` file is a test (SPEC-ATTR-003). A method, a function of an
//! inline module or one of a library file may be called `main` as well; it is an ordinary function.

use crate::analyzer::AnalyzedFunction;
use crate::parser::{DecoratorKind, FunctionDecl};
use crate::test_module_gate::is_test_by_name;

use super::CodeGenerator;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::codegen::rust) enum FunctionRole {
    /// The program starts here.
    Entry,
    /// `wj test` runs it.
    Test,
    Ordinary,
}

impl<'ast> CodeGenerator<'ast> {
    /// The role of the function being generated (`current_module_path` is the inline module that declares it).
    pub(in crate::codegen::rust) fn function_role(
        &self,
        func: &FunctionDecl<'ast>,
    ) -> FunctionRole {
        self.role_in(&self.current_module_path, func)
    }

    /// The role of an analyzed function of this file.
    pub(in crate::codegen::rust) fn role_of(
        &self,
        analyzed: &AnalyzedFunction<'ast>,
    ) -> FunctionRole {
        self.role_in(&analyzed.module_path, &analyzed.decl)
    }

    fn role_in(&self, module_path: &[String], func: &FunctionDecl<'ast>) -> FunctionRole {
        if !self.is_module && self.is_file_main(module_path, func) {
            return FunctionRole::Entry;
        }
        // `wj test` calls a type's function without a value and without arguments; one that takes any is no test.
        let callable = func.parent_type.is_none() || func.parameters.is_empty();
        let declared = func
            .decorators
            .iter()
            .any(|d| d.kind().is_some_and(DecoratorKind::is_test));
        if declared || (callable && is_test_by_name(&self.current_wj_file, &func.name)) {
            return FunctionRole::Test;
        }
        FunctionRole::Ordinary
    }

    /// Is this the `fn main` of the file itself? In the entry file the program starts there.
    fn is_file_main(&self, module_path: &[String], func: &FunctionDecl<'ast>) -> bool {
        module_path.is_empty()
            && func.parent_type.is_none()
            && self.idiom.entry_function.as_ref() == Some(&func.name)
    }

    /// A library file may carry a `fn main` of its own to try it out. It is left out of the library when nothing can
    /// use it: it is not exported and no call in the file names it.
    pub(in crate::codegen::rust) fn is_unused_library_main(
        &self,
        analyzed: &AnalyzedFunction<'ast>,
    ) -> bool {
        self.is_module
            && self.is_file_main(&analyzed.module_path, &analyzed.decl)
            && !analyzed.decl.is_pub
            && !self
                .call_targets
                .values()
                .any(|callee| *callee == analyzed.decl.name)
    }
}
