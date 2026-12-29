### Changed
- **`wj check` finds a value that is read after it was moved in more places.** It now refuses (WJ0007) a value that cannot be copied after it went into a list, tuple, struct, `Some` or `push`, and a variable written in the list of a `for` header (`for x in [a, b]`) that is read again or moved by every turn of an outer loop. The interpreter ran these programs, and the compiled build failed on them.

### Fixed
- `wj check` no longer refuses a program that moves an inner variable of the same name, or that stops (`exit`, `panic`) right after the move.
