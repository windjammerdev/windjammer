### Fixed
- **`wj test` finds the tests of a file that holds only `@property_test` functions.** A file without the text `@test` or `test_` was passed over without a message unless its name or folder said it holds tests.
