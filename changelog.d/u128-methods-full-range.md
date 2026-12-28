### Fixed
- **Interpreter: every integer method works on a `u128` above 2^127.** `x.isqrt()` never finished, `x.checked_ilog2()` was `None`, `x.wrapping_shr(100)` kept all its bits and `x.clamp(2, y)` stopped the program, while the compiled program was right. Each method `std/rust_core.wji` declares now has its own `u128` answer, and a newly declared one does not compile without it.
