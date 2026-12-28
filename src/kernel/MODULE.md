# src/kernel/

## Purpose
The kernel front end (S0-2). Finds the `@kernel`/`@tile` functions of a file and the device functions they
call, checks them against the device subset, and builds the typed kernel AST. No lowering: KIR v2 is the
only device IR, and it is built from this AST in a later slice.

## Inputs/Outputs
In: a parsed `Program`, the parser's `SpanSnapshot`, optionally the ownership analysis' facts.
Out: `Output { units: Vec<KUnit>, findings: Vec<Finding> }`.

## Invariants
- Every decision reads a declaration: decorators pick entry points, the kernel prelude (`prelude::SOURCE`,
  Windjammer text) declares the builtins and device memory types, the file's own items declare device
  functions, structs and enums, and the intrinsic registry declares what panics. No name heuristics.
- Written-ness comes from the analyzer's `mutated` facts (`facts.rs`); widths from the width facts. This module
  adds no decision path of its own for either.
- Compile-time sizes are literal array sizes only (const-item sizes are slice 2).
- A name device code reads is a local, a parameter, a payload-free enum variant, or a module-level `const` of a
  scalar or fixed-array type (`KExprKind::Const`). A `static` or an undeclared name is WJ0305.
- Every host pass checks a kernel file like any other file, device code included. Inside the units `check` returns
  (their extents are the parser's item spans, `Parser::item_spans`), `src/check/kernels.rs` drops only an
  unresolved-name finding whose name this prelude declares.
- One rule set: `wj check`, `wj build` and `wj test` all report `check`'s findings.

## Owns
The device subset rules and their codes: WJ0300 heap, WJ0301 string, WJ0302 trait object, WJ0303 recursion,
WJ0304 panic, WJ0305 outside the subset. The typed kernel AST (`ast.rs`) and its text dump (`dump.rs`).

## Never decides
Widths, ownership, lowering, backend selection, launch shapes.

## Allowed imports
Layer `ir`. Same imports as `src/ir/`. Contract: docs/MODULE_MAP.toml; enforced by tests/architecture.rs.

## Entry points
`kernel::check(program, spans, facts)`, `kernel::has_kernels(program)`,
`kernel::dump(units)`, `kernel::Facts::of(program)`. Wired into `wj check` by `src/check/kernels.rs`, and into
`wj build`/`wj test` through `check::build_gates::stop`.

## Tests
Unit tests in `prelude.rs`; `tests/kernel_front_test.rs` (filter `kernel_front`: valid corpus with a dump golden,
one test per rule); `tests/diagnostics/cases/kernel_*.wj`; `scripts/verify-kernel-front-mutations.sh`.
