### Fixed
- **A program's own type named `String` is that type in compiled code.** An element read from a list of the program's own `String` values was converted with `.to_string()`, which did not compile.
