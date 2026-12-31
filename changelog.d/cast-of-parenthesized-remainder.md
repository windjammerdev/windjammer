### Fixed
- **Cast of parenthesized integer arithmetic in a float argument.** `v.push(((k + 5) % 1000) as f64)` on a `Vec<f64>` (or a call to `f(x: f64)`, or `as f32` onto a `Vec<f32>`) no longer casts the inner `k + 5` to the float type, which failed to compile with E0277 (`f64 % i64`). A cast now hides the surrounding float target from its operand, as it already did for an integer target.
