### Fixed
- **A type's `test_*` function in a `*_test.wj` file no longer stops compiled `wj test`.** `impl Suite { fn test_total(self) .. }` got a `#[test]` attribute, which Rust refuses in an `impl`. Tests declared in a type run as they do interpreted.
