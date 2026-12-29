### Changed
- **`wj check` finds a value that is read after it was moved in more places.** It now refuses (WJ0007) a value that cannot be copied after it went into a list, tuple, struct, `Some` or `push`, also when only the next turn of a loop reads it. The interpreter ran these programs, and the compiled build failed on them.

### Fixed
- **A variable in the list of a `for` header can be used again.** `for s in [a, b] { .. }` followed by `println(a)`, or inside an outer loop, ran interpreted and did not build (E0382). The compiler copies the variable now, as in any other list, and a list may mix built text with literals (`[a, "x"]`).
- `wj check` no longer refuses a program that moves an inner variable of the same name, or that stops (`exit`, `panic`) right after the move.
