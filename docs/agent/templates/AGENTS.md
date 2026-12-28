# Agent instructions for this Windjammer project

This project is written in Windjammer (`.wj`), a Rust-family language with inferred ownership. It is not in
your training data: do not write Rust or Python syntax. The `windjammer` skill in `.claude/skills/windjammer/`
(refresh it with `wj agent install`) holds the loop and rules below in more detail; `wj docs idioms` prints the short sheet.

## Workflow (every change)

1. Edit `.wj` files in small steps.
2. `wj check --json <path>`: fix every diagnostic (JSON with spans and repair hints; exit 1 on errors).
3. `wj run --interpret <file>`: run it and read the output. Exit status 126 means a capability was denied: the message contains the exact `[capabilities]` line to add to `wj.toml` (or `--allow ...`); apply it, do not work around it.
4. `wj test --interpret .`: tests are `@test` / `test_*` functions in `*_test.wj` files.
5. `wj build`: production build. Run it before calling a change done: the interpreter can accept code the compiled build rejects. Report compiler bugs with a minimal repro instead of working around them.

`wj run --verify <file>` does check, interpret, build and compare in one command; it ends with `wj verify: OK`.

Before writing an unfamiliar construct, run `wj docs <terms>`; it searches stdlib signatures, built-in methods,
idioms and verified example programs offline. `wj explain <CODE>` explains any diagnostic code.

## Style rules

- `println("${x}")`, `[1, 2]`, no macros, no `#[derive]`, no `&`/`&mut`, no `.iter()`, no `.unwrap()`/`.expect()`.
- `let mut` for mutation; receivers are plain `self`; types are `int`, `float`, `string`, `Vec<T>`, `HashMap<K, V>`.
- `split`, `lines` and `chars` return iterators: `.collect()` into a `Vec` before indexing.
- Errors are `Result`/`Option` with `match`, `?` and `unwrap_or`.
- Format with `wj fmt`; check Rust-isms with `wj lint`.

## Toolchain

Use the `wj` the project expects (`wj version` shows the build). A stale binary on `PATH` reports errors for syntax
the project already uses: check the version first when diagnostics look wrong.

## Project layout

```
wj.toml            project manifest
src/main.wj        entry point (fn main)
src/<module>.wj    one module per file, imported with `use <module>::name`
tests/*_test.wj    tests
```
