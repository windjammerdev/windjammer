### Fixed
- **A call through a local closure forwards to the closure.** When a function passed its parameter to a local closure named like a sibling module's free function (bound by a `let`, inside an `if` block, or by a match arm), ownership inference used the free function's modes and the generated Rust did not compile (E0308). Locals now follow the same scope rule as the IR.
