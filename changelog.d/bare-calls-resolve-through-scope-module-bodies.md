### Fixed
- **A function's body is its own module's.** When two modules each declared a private `note`, the borrow passes could read the other module's `note` body, depending on module order, and give `run_b(text: &str)` in one order and `run_b(text: String)` in the other. They now resolve a function by its module path.
