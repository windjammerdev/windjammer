### Fixed
- **A discarded expression in the middle of a body is no longer checked against the return type.** `wj check` reported WJ0027 ("must be U8 (implicit return) but was I64") on a statement such as `self.entities.pop()` placed before the tail of a `-> Vec<u8>?` method; only the body's last statement, and the branch tails of an `if` or `match` in that position, now meet the return type.
