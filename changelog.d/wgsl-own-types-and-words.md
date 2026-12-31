### Fixed
- **WGSL builds read types and decorator words by what they are.** `f32` and `u32` work like `float` and `uint` in vectors, matrices and struct layouts, a program's own `struct sampler` is laid out as a struct, and an unknown `@storage(..)` access mode or `@compute(..)` argument is an error instead of being dropped.
