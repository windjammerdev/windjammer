### Fixed
- **A program's own `trait Display`, `trait Drop` or `trait Add` is its own.** A trait that shares its name with one of Rust's now compiles and runs like any other, beside std's in another module of the same package; before, the compiler went by the name, and most such programs were refused with WJ0099 or ran a destructor nobody wrote.
