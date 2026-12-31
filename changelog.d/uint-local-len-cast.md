### Fixed
- **A `uint` local takes a length at its own width.** `let count: uint = s.len()` now compiles to `let count: u64 = (s.len() as u64);`; before, a second `as u32` made rustc refuse the generated Rust.
