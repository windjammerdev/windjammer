### Fixed
- **A literal beside a generic function's result has the result's width.** With `fn keep<T>(items: Vec<T>) -> Vec<T>` and `bytes: Vec<u8>`, `keep(bytes)[0] == 200` was compiled as `== 200_i64` and refused by rustc; a type parameter is now one type in a call's arguments and its result.
