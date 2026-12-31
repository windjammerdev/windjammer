### Fixed
- **`env!("CARGO_MANIFEST_DIR")` in a package's Rust half names that package in interpreted runs too.** It named the generated crate in the cache, so a file next to `wj.toml` was not found.
