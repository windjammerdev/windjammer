### Added
- **`overflowing_sub` works in both engines, on every integer width.** `wj check` refused it as an unknown method although `overflowing_add` and `overflowing_mul` worked. `next_power_of_two` now stops the interpreted program when the result does not fit (`200u8`), as the compiled one does.
