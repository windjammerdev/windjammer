### Fixed
- **Interpreter: a program's own `enum Option`, `Result` or `Ordering` is its own type.** Its methods `unwrap`, `is_ok` or `reverse` were std's, whatever the program declared, and `json.to_string` wrote `Option::Just(4)` as `4`. An enum with `@derive(Ord)` has `min`, `max` and `cmp` now, and a trait the program itself calls `Ord` no longer decides `max` of a list or an option.
