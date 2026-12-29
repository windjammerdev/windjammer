### Fixed
- **`wj check` no longer loses its findings after a `'"'`.** A quote in a char literal was read as the start of a string, so a missing `mut` (WJ0051) and other findings later in the file were dropped, and the build then failed inside the generated Rust.
