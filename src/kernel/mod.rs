//! The kernel front end: checks `@kernel`/`@tile` functions and the device functions they reach
//! against the device subset, and builds the typed kernel AST. See `MODULE.md`.

pub mod ast;
pub mod dump;
pub mod facts;
pub mod front;
pub mod prelude;

pub use dump::dump;
pub use facts::Facts;
pub use front::{check, has_kernels, Finding, Output};
