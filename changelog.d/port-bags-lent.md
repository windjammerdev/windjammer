### Fixed
- **A struct whose fields only have read-only methods called on them is lent.** `deps.verifier.verify(token)` no longer makes the function take `deps` by value.
