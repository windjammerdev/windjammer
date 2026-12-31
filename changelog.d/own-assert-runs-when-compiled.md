### Fixed
- **A program's own `assert` is the one that runs when compiled.** The generated Rust called the built-in `assert!` instead, which stopped the program or gave no value; the interpreter was right already.
