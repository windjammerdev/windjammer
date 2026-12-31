### Improved
- **Interpreted loops that pass a vector of plain number literals to a small helper stay in machine code.** A `Vec<int>` or `Vec<f64>` filled from untyped values (`let mut i = 0`, `v.push(i)`) no longer sends the loop back to the slower engine at every fresh vector; output is unchanged.
