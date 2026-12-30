# src/auto_clone/

## Purpose
Automatic clone insertion analysis. `src/auto_clone.rs` holds `AutoCloneAnalysis`, its public entry points and the private `Usage` types; this directory holds the rest of its methods, one file per concern. Every file adds methods to `AutoCloneAnalysis`.

## Inputs/Outputs
In: function bodies (`parser` AST) and, optionally, a `SignatureRegistry`. Out: `AutoCloneAnalysis` (clone sites, string-literal variables, dying bindings) read by codegen.

## Invariants
- Users never write `.clone()`: a value that is moved and used again, passed to an owning callee and used again, or stored and used again gets a clone site.
- Methods with no outside caller stay private to their file; a method another file in this directory calls is `pub(super)`.
- Files that read signature registries by name (`callee_arg_field_extracts`, `method_call_arg_usage_kind`, `free_call_arg_usage_kind_by_name`, `callee_is_runtime_std_baseline`) stay in `src/auto_clone.rs`, where the per-file ratchet rows already count them.

## Owns
Usage collection over statements and expressions, call-argument usage kinds, binding reuse, per-variable usage analysis, self-field moves, writeback detection, string-literal variables.

## Never decides
Rust text generation, ownership modes of parameters (`analyzer`), where a clone is printed (`codegen`).

## Allowed imports
Layer `ownership`. Contract: docs/MODULE_MAP.toml; enforced by tests/architecture.rs.

## Entry points
`AutoCloneAnalysis::new`, `analyze_function`, `analyze_function_with_registry`, `needs_clone`, `needs_clone_anywhere` (src/auto_clone.rs).

## Tests
src/auto_clone_tests.rs (included from `src/auto_clone.rs`), plus `tests/auto_clone`.
Run: `cargo test --release --test 'all*' auto_clone`; architecture rules: `cargo test --release --test 'all*' architecture`.
