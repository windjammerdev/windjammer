---
name: windjammer
description: Write, check, run, test and build Windjammer (.wj) code. Use when a task touches .wj files, a wj.toml project, or the `wj` CLI; Windjammer is absent from model training data, so follow this skill instead of guessing from Rust or Python.
---

# Windjammer skill

Windjammer is a Rust-family language with inferred ownership that transpiles to Rust. Do not write Rust syntax.
Run `wj docs idioms` once per session for the short sheet; `wj docs <terms>` searches the full reference, the stdlib and verified examples offline.

## The loop (always in this order)

1. Write or edit the `.wj` file (small steps; one function at a time).
2. `wj check --json FILE_OR_DIR`: front-end check without cargo or rustc. Output is one JSON object
   `{success, diagnostics:[{code, severity, message, primary_span:{file,line_start,col_start}, help, fixes}]}`.
   Exit 1 when `success` is false. Fix every error; `wj check --fix` applies `machine_applicable` fixes.
3. `wj run --interpret FILE`: instant execution (no cargo, no rustc). stdout is program output only. Exit 126 = capability denied: the error prints the `[capabilities]` block to put in `wj.toml` (or an `--allow` flag). Exit 101 is a panic; 2 means the construct is unsupported in the interpreter.
4. `wj test --interpret DIR_OR_FILE`: runs `@test`, `test_*` and `@test_cases` functions in `*_test.wj`.
5. `wj build FILE_OR_DIR`: the production path (Rust + cargo). Never call a change done before this succeeds and the compiled run (`wj run --compiled FILE`) prints what the interpreter printed; `wj run --verify FILE` does check, interpret, build and compare in one command and ends with `wj verify: OK`. If the build fails on code the interpreter runs, shrink to a minimal repro and report it rather than contorting the source.

## Look things up before writing an unfamiliar idiom

| Need | Command |
|------|---------|
| a method or stdlib function | `wj docs <terms>` (e.g. `wj docs hashmap entry`, `wj docs sort_by_key`) |
| an error or lint code | `wj explain WJ0001` |
| a worked example | `wj docs <tag>` lists the verified example programs; each is complete, with its output |
| Rust-isms in existing code | `wj lint FILE`, then `wj fix PATH` |
| formatting | `wj fmt FILE` |

Look first for: split and collect, process exit status, trait objects, recursive enums, owned strings, mutation through `self`.

## Signatures the rules rely on

Copied from `agent_index/builtins.txt`, the index `wj docs` serves, and checked against the canonical std surface; `wj docs <name>` shows the rest.

<!-- skill-signatures:begin (generated from agent_index/builtins.txt by scripts/wj/skill_signatures.wj; do not edit) -->
- intrinsic: `println(msg: string)`
- string: `s.split(sep) -> Iter<string>`
- string: `s.lines() -> Iter<string>`
- string: `s.chars() -> Iter<char>`
- Iterator: `it.collect() -> Vec<T>`
- string: `s.parse::<T>() -> Result<T, string>`
- Vec: `v.len() -> int`
- Vec: `v.sort_by_key(|x| key)`
- HashMap: `m.entry(k).or_insert(v)`
<!-- skill-signatures:end -->

## Rules of thumb

- `println("${x}")`, never `println!`; `[1, 2]`, never `vec![]`; no `#[derive]`, no `&`/`&mut`, no `.iter()`,
  no `.unwrap()`/`.expect()`, no `"lit".to_string()`, no trailing `return`, no semicolons.
- Mutation needs an explicit `let mut`; method receivers are plain `self` and mutation of it is inferred.
- Use `int`/`float`/`string`; handle `Result`/`Option` with `match`, `?`, or a default: `x ?? d` (not `unwrap_or`).
- `split`, `lines` and `chars` give an iterator, not a list; `.collect()` into a typed `Vec` before indexing or `.len()`:

```windjammer
// expect: 3 b
fn main() {
    let parts: Vec<string> = "a b c".split(" ").collect()
    println("${parts.len()} ${parts[1]}")
}
```

- Print `Result`/`Option`/`Vec` with `${x:?}`. Sort `HashMap` keys before printing.
- `len()` is `usize` when compiled: convert with `as int`. Annotate integer bindings captured by closures or tuples (`let offset: int = 10`).

## Interpreter versus compiled build

The interpreter is the fast loop; the compiled build is the product. They agree on documented programs, and these are the known differences (`docs/known-gaps.md` in the compiler repository):

- A type reached only through a function result may need an explicit `use module::Type` to build, though it runs interpreted.
- A `defer` inside a loop body runs each pass when compiled and never when interpreted.
- Integer literal widths are inferred more loosely in the interpreter (one integer type): annotate when the width matters.
- Every module must be reachable from the project's entry point and its `mod.wj`; a missing one only fails when compiled.

## Versions

Use the `wj` that matches the project: `wj version` prints the exact build, and a stale binary on `PATH` produces diagnostics for syntax the project already uses. If errors look impossible, run `wj version`, compare it with the version the project documents, and update or select the right binary before changing any code.

## Never claim success from a check alone

Show the `wj run --interpret` or `wj test --interpret` output, and the `wj build` result for anything that ships.
