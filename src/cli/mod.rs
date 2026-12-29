// CLI module for unified wj command
//
// This module provides the implementation for all CLI subcommands.

pub mod add;
pub mod agent_files;
pub mod agent_wrap;
pub mod backend_refusal;
pub mod build;
pub mod build_caps;
pub mod build_json;
pub mod cache;
pub mod cache_gc;
pub mod caps;
pub mod check;
pub mod clean;
pub mod clean_generated;
pub mod code_mode;
pub mod crate_host_build;
pub mod crate_host_pkg;
mod dep_gens;
pub mod economics;
pub mod eject;
pub mod errors;
pub mod eval;
pub mod explain_effects;
pub mod explain_ownership;
pub mod fix;
pub mod fmt;
pub mod host_build;
pub mod lint;
pub mod lock;
pub mod mcp_bind;
pub mod new;
mod new_templates;
pub mod optimize;
pub mod reduce;
pub mod remove;
pub mod replay;
pub mod run;
pub mod run_dev;
pub mod run_exe;
pub mod rust_surface;
pub mod self_install;
pub mod speculate;
pub mod stdin_diagnostics;
pub mod stdin_text;
pub mod test;
pub mod tmp_janitor;
pub mod update;
pub mod verdict;
pub mod verify;
pub mod watch;
pub mod widths_gate;

