### Fixed
- **A list that a function only loops over and reads is lent.** `for m in metas { if m.name == x { .. } }` no longer makes the function take the list by value, so callers no longer copy it.
