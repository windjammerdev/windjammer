# test_runner

## Purpose
Implement `wj test`: discover Windjammer tests, compile them into a throw-away
harness crate next to the project library, run `cargo test`, report.

## Inputs/Outputs
In: `TestRunOptions` (path, filter, `list`, `allow_empty`, library/layout flags).
Out: process exit status (non-zero on test failure, scan errors, or zero tests),
human or JSON report.

Before either engine runs a test, `check::build_gates::stop_tests` runs the checks that stop a build over the program of
the selected test files; the interpreted engine runs `check::build_gates::check_tests` instead, which also runs the whole
`wj check` (injected by the caller as `cli::check::require_clean_program`, so the runner stays below `cli`) once per program of `test_programs` (the package a test runs in, or the
lone file), so it never runs a program the checker refuses and checks exactly what the runner loads (gate:
tests/interpret_test_runs_checker_test.rs).

## Files
- `test_discovery.rs` — walks the root, decides which files to parse, returns `Discovery`
  (files with tests, per-file errors) and assigns collision-free module names.
- `test_extraction.rs` — pure AST walk: `@test`/`test_*` functions at top level, in inline
  `mod`s and receiver-less `impl` functions.
- `test_harness.rs` — pure helpers: filter selection, `#[test]` marking, harness `lib.rs`.
- `test_execution.rs` — library compile, FFI copy, harness crate generation (IO).
- `reach.rs` — the reach index: per test, the definitions of its program it reaches transitively, built on `resolve`
  and `check`'s AST visitor; `--reaching NAME` keeps the tests whose reach holds `NAME`.
- `def_hash.rs` — a content hash of each definition over its AST without spans, comments or layout.
- `affected.rs` — `--affected [--base REV]`: maps git's change set since `REV` to changed definitions (by
  `def_hash`, both sides parsed) and keeps the tests whose file changed or whose reach holds one.
- `layout_detect.rs`, `options.rs`, `test_reporting.rs`, `util.rs`.

## Invariants
- The naming rule lives in `crate::test_module_gate` (shared with module-system gating).
- One bad file never hides the others; all scan errors are reported together and are fatal.
- Finding zero tests (or a filter matching none) is an error unless `--allow-empty`.
- `--reaching` errs toward running a test: a test whose reach is unknown is kept, and a type reaches the methods of
  its trait impls.
- `--affected` fails closed: when the change set cannot be mapped to definitions (no work tree, a shallow clone, an
  unknown revision, a non-source or deleted file, a change outside any definition, a removed definition, a changed
  constant or static), every test runs and the run prints why. A call the resolver leaves unresolved (not std or
  external) makes the caller's reach unknown, so its tests run. Doctests have no reach: every doctest runs whenever
  anything changed or the change set cannot be computed. Keeping no test is a pass.
- The harness `lib.rs` declares exactly the modules that were compiled.
- Module names are unique: stem if unique, else root-relative path joined by `__`.

## Owns
Test discovery/extraction, harness crate generation, filter, reach and change selection, test reporting.

## Never decides
Ownership/codegen behavior, which cargo features a project uses.

## Allowed imports
`lexer`, `parser`, `compiler` (build entry points), `cargo_cache`, `config`, `test_module_gate`, `resolve` and
`check::semantic`'s visitor (the reach index), `git` (the change set for `--affected`).

## Entry points
`run_tests`, `run_tests_with_options`.

## Test
`cargo test --lib test_runner`, `cargo test --release --test all wj_test_`.
