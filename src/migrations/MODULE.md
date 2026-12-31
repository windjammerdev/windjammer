# src/migrations/

## Purpose
Release migrations: the rules of `migrations/to-X.Y.Z.wj` (one data file per release, embedded with `include_str!`) and the one engine that applies them to source text. `wj fix --to V` chains the rule files of the releases in (from, V]; `wj fix` and `wj check --fix` apply every rename through `removed_names`, the view of the rules that the diagnostics (WJ0002, WJ0015, the removed `String` decodes) quote.

## Inputs/Outputs
In: a rule file's text; source text. Out: `Vec<Rule>` (`Rename`, `Module`, `Method`, `Note`), or an error naming the file, the rule and the field; `Applied { text, rewrites, fired, notes }`.

## Invariants
- A rule file is a Windjammer program read by the normal lexer and parser; its `RULES` constant is a list of struct literals. The loader reads that literal and never evaluates code. A malformed rule is an error and is never dropped.
- Rule ids are unique within a file and name the golden pair `tests/migrations/<id>/{before,after}.wj` (`tests/migrations_test.rs`); every file under `migrations/` is in `RELEASES`.
- `apply` is idempotent and never touches strings, chars or comments. It rewrites a site only when the resolver (`facts.rs`: the file parsed and resolved by `resolve::resolve_program`, as `check::std_calls` judges std calls) says it is the std item the rule names; the program's own items, locals and other libraries' imports are kept, and a site it cannot place (a glob import that may provide it, a file that does not parse) is a note, never a guess. A `use` line is added unless the file's resolved imports hold it. A `Note` reports and never rewrites.
- One way (ADR-0039): a removed std spelling has exactly one rule, and `removed_names` reads its tables from the rules, not from a second copy.

## Owns
Which std spellings were removed in which release, what each became, and how the rewrite is written (including the `use` line it needs).

## Never decides
Whether a program type-checks; which release a project is on (`cli::fix` resolves `--from` from the toolchain pin).

## Allowed imports
`lexer`, `parser`, `parser_impl`, `resolve`, `source_map`, `platform` (layer `resolve`).

## Entry points
`parse_rules`, `chain(from, to)`, `all_rules`, `apply`, `parse_version`, `import_offset`. `removed_names::{replacement, range_method, string_decode, removed_decode_message, removed_string_decode_call, utf8_decode, fix}`.

## Tests
Unit tests in `mod.rs` (the loader, its errors, notes, versions, resolution: another library's same-named function, a program module named like a std module, a comment naming the import, `&` dropping), `facts.rs` (what the resolver reports per written call) and `removed_names.rs` (the renames; `tests/fixtures/removed_names/` is the golden every rename runs through). `tests/migrations_test.rs` (a golden pair per rule, no orphans, every file registered; every rewriting rule's after.wj passes `wj check` and prints the same interpreted and compiled). `wj fix --to` cases in `tests/promises/fmt_fix.toml`.
