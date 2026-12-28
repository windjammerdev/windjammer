# src/module_system/

## Purpose
Module discovery and import resolution: builds the module tree from directories and `mod.wj`, resolves imports, generates `lib.rs`/`mod.rs`.

## Inputs/Outputs
In: project root path. Out: `ModuleTree`, generated module files.

## Invariants
- Directory structure is the source of truth; explicit `pub mod`/`pub use` are respected.

## Owns
Module graph and resolution.

## Never decides
Type or ownership analysis.

## Allowed imports
Layer `resolve`. May import: every module in a lower layer (support < syntax). No known violations.
Contract: docs/MODULE_MAP.toml; enforced by tests/architecture.rs.

## Entry points
`discover_nested_modules`, `generate_lib_rs`, `generate_mod_rs_for_submodule` (src/module_system/mod.rs).
`GENERATED_MOD_RS_HEADER`, `is_generated_mod_rs`: the first line of every `mod.rs` a build writes, and the one check that
tells such a file from hand-written Rust.
`sources::{wj_files_under, program_sources}`: the one `.wj` walker (behind `compiler::find_wj_files`) and the files +
module paths of a program, shared by the compiler, the resolver and the interpreter.
`sources::{entry_files, build_inputs}`: the files a compiled build of a path translates (a lone file plus the sibling
modules its `use` lines reach), shared by `wj build` and the `wj test` harness so both declare the same modules.
`script_modules::{walk, reached_files, start_of}`: the modules a program started from one file reaches; one walk for the
checker (`Reach::Build`, every file a build or a run can load) and the interpreter (`Reach::Roots`).
`fs_memo::FsMemo`: what one pass of a run learns about the file system (canonical paths, `is_file`, directory listings,
module files, file texts and their parsed items), so a pass over many test files of one tree reads each file once and
canonicalizes each path once. A run owns its memos and passes them down; the `*_in` forms take one
(`script_modules::{reached_files_in, start_of_in, path_under_in}`, `check::files::collect_in`), and the plain forms
build a fresh memo per call. `FsMemo::counts` is the work a memo did (gates: tests/test_programs_scaling_test.rs,
tests/durable_sites_cache_test.rs).
`sources::package_crate_root`: the package and crate root a test file runs in, for the interpreter and `wj test`'s checks.
`sources::{test_program_sources, TestProgram}`: the files of the program a package's test file runs in and the module
path it is mounted at, shared by the interpreter's loader and `wj test --reaching`.
`project::{resolve_run_target, bin_targets, find_manifest_dir}`: go-style `wj run` discovery (`wj.toml` upward,
`--bin`, `cmd/<name>/main.wj`, `src/bin/<name>.wj`), shared by interpreted and compiled runs.
`project::{entry_module_roots, script_module_roots, is_crate_root_entry}`: where a single-file run or build looks its
modules up (a crate root owns its directory; a script also reaches its package), shared by the interpreter's
`script_sources` and the compiler's `lone_script_modules`.

## Tests
tests/module_declaration*_test.rs and inline tests.
Run: `cargo test --release --test all <filter>`; architecture rules: `cargo test --release --test all architecture`.
