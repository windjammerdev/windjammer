### Changed
- **`wj check` refuses an unknown `@arg` option.** `@arg(shrot: 'o')` passed `wj check`, ran in the interpreter and failed only in the generated Rust; so did `@arg("text")`, which names no option. Both are now an error at the word, in every engine, with the known options and a suggestion.
