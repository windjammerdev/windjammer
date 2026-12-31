# src/analyzer/

## Purpose
Ownership, borrow and mutability inference over the parsed AST. For every function it decides whether each parameter is owned, borrowed or mutably borrowed, whether `self` is `&self`/`&mut self`/`self`, and records optimization hints (clone, string, SIMD, defer-drop detectors).

## Inputs/Outputs
In: `parser::Program` (+ global/external `SignatureRegistry`). Out: `Vec<AnalyzedFunction>`, the `SignatureRegistry`, and trait/type info consumed by `ir` and `codegen`.

## Invariants
- `field_cloneability.rs`: a field type with no `Clone` (channel end, lock guard, file, trait object, or a struct holding one) moved out of `self` makes the receiver owned; Clone fields are read under `&self` and cloned.
- Analysis is read-only over the AST; results live in `AnalyzedFunction`/`SignatureRegistry`, never in the AST.
- `trait_receivers.rs` (SPEC-OWN-004): a trait method writes its receiver when its declaration says `&mut self` or any implementation writes; the fact is joined over every file's implementations, only grows, and answers a call on a bound-typed place (`impl T`, `D: T`, `where`, `dyn T`, supertraits) in the convergence and full passes. Gate: tests/trait_receiver_writes_test.rs.
- Multi-pass compilation re-runs the analyzer with `new_with_copy_structs` and global signatures; results must be deterministic.
- `library_types.rs`: every file of a library build is analyzed with the `type` aliases, generic type parameters and declared constants of the other files, so a value declared in another module has its declared type; a name two files declare differently belongs to neither.
- `signature_registry.rs` is the only place that should look signatures up by name (`get_signature(&str)` is ratcheted).
- Identity (C3, docs/spec/c3-inventory.md): an inline-module item is registered under its module-qualified path (`a::take`, `a::Counter::new`) as well as the legacy bare key; `AnalyzedFunction::module_path` and `is_analysis_of` (shared arena body) identify a definition. A bare call inside `mod m` resolves to `m::f` first (`SignatureRegistry::scoped_key`); a bare call to a name the file imports with `use` resolves to that path (`parser::use_imports`, `AnalyzedFunction::imported_paths`, `SignatureRegistry::imported_free_function` in `signature_registry/identity.rs`), never to a same-named method. Suffix searches never pick the first of several homonyms. A type name that stands for more than one type (two modules declare `Pair`) is resolved in the module that wrote it: `signature_registry/type_scopes.rs` (`TypeScopes`), asked for function and method results by the IR solver and the generator, and applied to the library field table.
- A call is linked by what it names (`callee_links.rs`, `signature_registry/identity/call_links.rs`): a method by its receiver's declared type, a call of a local value (closure, parameter) by its binding (no signature), a free call by the function in scope; a free call never reads a method's signature, nor a method call a free function's. A receiver of unknown type links only to the one method of that name in the program (`only_method_named`), never to one of several. Gate: tests/callee_rename_invariance_test.rs (renaming a callee changes nothing), tests/call_links_by_declaration_test.rs.
- `signature_registry/runtime_std.rs` owns the scanned runtime std module names (`register_runtime_std_module`, `runtime_std_module_names`: sorted, deduplicated, all layers via `layers()`); the set is a `BTreeSet`, so no hash iteration.
- `passthrough_inference.rs` is a hub: its methods are split by concern into `passthrough_inference/`, each file adding methods to `Analyzer`. Methods that read signatures by name stay in the hub file, where the per-file ratchet rows count them.
- `string_optimization.rs` is a hub: its methods are split by concern into `string_optimization/`, each file adding methods to `Analyzer`; methods that read signatures by name stay in the hub file, where the per-file ratchet rows count them.

## Owns
Parameter ownership inference (`parameter_analysis`, `borrow_analysis`, `passthrough_inference`), self receiver inference (`self_*`), mutation detection, signature registry, type/trait collection, optimization detectors (`optimization_detectors/`), usage tracking (`usage_tracking/`), the `std::arena` escape check and feature gate (`arena_escape.rs`, WJ0160/WJ0161, ADR-0025; also run by the interpreter loader), the structured-concurrency check (`task_structure.rs`, WJ0190, ADR-0004: every task is waited on; also run by the interpreter loader, reported with a fix by `check/tasks.rs`).

## Never decides
Rust text generation, numeric widths (`type_inference`/`ir::numeric_solver`), call-site coercion, name resolution to DefIds (not yet built).

## Allowed imports
Layer `ownership`. May import: every module in a lower layer (support < syntax < resolve < types) and peers `auto_clone`. Known violations (tracked in docs/architecture-allowlist.toml, may only shrink): `codegen`, `ir`, `metadata`.
Contract: docs/MODULE_MAP.toml; enforced by tests/architecture.rs.

## Entry points
`Analyzer::new()` / `Analyzer::new_with_copy_structs(set)`, then `analyze_program` / `analyze_program_with_global_signatures` (src/analyzer/mod.rs). Called from `compiler::compilation_pipeline`.

## Tests
tests/analyzer_*_test.rs (13 files), plus ownership cases in tests/codegen_*; inline unit tests.
Run: `cargo test --release --test all <filter>`; architecture rules: `cargo test --release --test all architecture`.
