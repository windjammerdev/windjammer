### Fixed
- **A `usize` counter stored in a `Vec<int>`, `HashMap` or other list of `int` is an `int` when interpreted.** `v.push(i)` followed by `v[0] - 5` failed with "attempt to subtract with overflow" under `--interpret`; the compiled program was right.
