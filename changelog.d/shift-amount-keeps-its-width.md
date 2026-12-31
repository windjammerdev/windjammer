### Fixed
- **A shift amount keeps its own integer width.** `x >> n` and `x << n` (and `>>=`, `<<=`) take an amount of any integer type and have the left operand's type, so `put(x >> trail, bits)` with `x: u64`, `trail: u32` and a u64 parameter, or `let z: u32 = x >> s` with `s: u64`, no longer fails with a numeric type conflict, and `let one: u64 = 17 << n` with `n: u32` is a u64 shift.
