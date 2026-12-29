//! Windjammerscript: the Windjammer interpreter (`wj run --interpret`, `wj test --interpret`, `wj repl`).
//!
//! See `MODULE.md` for the architecture and `docs/INTERPRETER.md` for status and design.

mod analysis;
pub mod builtins;
pub mod caps;
// The `durable fn` journal is one source shared with `windjammer-runtime`: see crates/windjammer-runtime/src/durable_core/mod.rs.
#[path = "../../crates/windjammer-runtime/src/durable_core/mod.rs"]
pub mod durable_core;
mod host_api;
mod property_test;
mod test_api;
// Raw sockets (ADR-0032): one source shared with `windjammer-runtime` (crates/windjammer-runtime/src/net_core/mod.rs).
mod c_library;
mod call;
mod coerce;
pub mod compiled_facts;
mod contracts;
pub mod crate_host;
pub mod debugger;
mod defaults;
pub mod deps;
pub mod durable_rt;
pub mod effect_port;
pub mod engine;
pub mod error;
pub mod error_report;
mod eval_expr;
mod eval_stmt;
mod failure_locals;
mod fasthash;
pub mod features;
mod format;
mod from_impls;
mod generics;
mod heap;
pub mod host_bridge;
mod hot;
pub mod int;
mod intrinsics;
mod iter;
mod kmap;
pub mod limits;
pub mod loader;
mod locks;
pub mod mcp_host;
mod moves;
mod native;
#[path = "../../crates/windjammer-runtime/src/net_core/mod.rs"]
pub(crate) mod net_core;
mod ops;
pub mod parse_share;
mod pattern;
mod place;
pub mod preflight;
pub mod project;
mod register;
pub mod repl;
mod resolved;
pub mod rowpack;
pub mod runner;
mod scalar_pipe;
mod sched;
mod scope;
mod slicing;
pub mod source_scan;
#[cfg(not(target_arch = "wasm32"))]
pub mod test_watchdog;
mod type_keys;
mod u128ops;
pub mod value;
pub mod vecbody;
mod virtual_cwd;

pub use engine::Interpreter;
pub use error::{ErrorKind, RuntimeError};
pub use value::Value;
