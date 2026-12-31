### Fixed
- **A range index passed to a `Vec<T>` parameter compiles.** `count(bytes[0..2])` with `count(bytes: Vec<u8>)` no longer fails rustc with E0308: the compiled call copies the range into a new list (`bytes[0..2].to_vec()`), as the interpreter does; a `&[T]` parameter still borrows the range.
