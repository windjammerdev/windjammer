### Fixed
- **A library file that imports `std::collections` infers its number widths again.** In a library of several files, a counter stored in an untyped `HashMap::new()` could be typed `i32` beside an `i64`, and the build failed.
