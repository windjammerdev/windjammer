### Fixed
- **An `int` compared with or added to arithmetic on a length casts the whole arithmetic.** `x <= 3 * v.len()`, `x >= v.len() / 2` and `x + v.len() - 1` (with `x` an `int` whose width the compiler leaves to the cast, such as a map value) now compile to `((3 * v.len()) as i64)`; before, the cast covered only `v.len()` and rustc refused the generated program.
