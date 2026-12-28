# src/migrations/

## Purpose
Release migrations: the rules of `migrations/to-X.Y.Z.wj` (one data file per release, embedded with `include_str!`) and the one engine that applies them to source text. `wj fix --to V` chains the rule files of the releases in (from, V]; `wj fix` and `wj check --fix` apply every rename through `removed_names`, the view of the rules that the diagnostics (WJ0002, WJ0015, the removed `String` decodes) quote.

## Inputs/Outputs
In: a rule file's text; source text. Out: `Vec<Rule>` (`Rename`, `Module`, `Method`, `Note`), or an error naming the file, the rule and the field; `Applied { text, rewrites, fired, notes }`.

## Invariants
- A rule file is a Windjammer program read by the normal lexer and parser; its `RULES` constant is a list of struct literals. The loader reads that literal and never evaluates code. A malformed rule is an error and is never dropped.
- Rule ids are unique within a file and name the golden pair `tests/migrations/<id>/{before,after}.wj` (`tests/migrations_test.rs`); every file under `migrations/` is in `RELEASES`.
- `apply` is idempotent and never touches strings, chars or comments, or calls of a function the file defines itself. A `Note` reports and never rewrites.
- One way (ADR-0039): a removed std spelling has exactly one rule, and `removed_names` reads its tables from the rules, not from a second copy.

## Owns
Which std spellings were removed in which release, what each became, and how the rewrite is written (including the `use` line it needs).

## Never decides
Whether a program type-checks; which release a project is on (`cli::fix` resolves `--from` from the toolchain pin).

## Allowed imports
`lexer`, `parser`, `parser_impl`, `source_map`, `platform` (layer `syntax`).

## Entry points
`parse_rules`, `chain(from, to)`, `all_rules`, `apply`, `parse_version`, `import_offset`. `removed_names::{replacement, range_method, string_decode, removed_string_decode_call, utf8_decode, fix}`.

## Tests
Unit tests in `mod.rs` (the loader, its errors, notes, versions) and `removed_names.rs` (the renames; `tests/fixtures/removed_names/` is the byte-identity golden recorded with the engine these rules replaced). `tests/migrations_test.rs` (a golden pair per rule, no orphans, every file registered). `wj fix --to` cases in `tests/promises/fmt_fix.toml`.
