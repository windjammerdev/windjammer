### Fixed
- **Go and JavaScript builds start only at the root `fn main`.** A function `main` inside a `mod` of a library was run as the program; it is an ordinary function now, as in the interpreter.
