//! Facts the kernel front end reads and never decides: which parameters a function writes, from
//! the ownership analysis' `mutated` facts (ADR-0017). Read only.

use crate::parser::Program;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Default)]
pub struct Facts {
    /// Function name -> the parameters it writes. A function missing here has no facts.
    pub written: BTreeMap<String, BTreeSet<String>>,
}

impl Facts {
    /// Run the ownership analysis over `program` and keep its written-parameter facts. A failed or
    /// panicking analysis yields no facts (the dump then shows the access as unknown).
    pub fn of(program: &Program<'_>) -> Facts {
        let run = || {
            let mut analyzer = crate::analyzer::Analyzer::new();
            analyzer.analyze_program(program).map(|(functions, _, _)| {
                functions
                    .into_iter()
                    .map(|f| {
                        (
                            f.decl.name.clone(),
                            f.mutated_parameters.into_iter().collect::<BTreeSet<_>>(),
                        )
                    })
                    .collect::<BTreeMap<_, _>>()
            })
        };
        let result = crate::quiet_panics::quietly(|| {
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(run))
        });
        match result {
            Ok(Ok(written)) => Facts { written },
            _ => Facts::default(),
        }
    }
}
