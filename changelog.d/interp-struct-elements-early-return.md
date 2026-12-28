### Improved
- **Interpreted loops over lists of structs and calls of helpers with an early return run 6 to 24 times faster.** `let p = v[i]`, `dot(v[i], v[i + 1])`, `Vec3::new(..)`, a helper that returns early or returns a struct, and `if` used as a value now run as machine code.
