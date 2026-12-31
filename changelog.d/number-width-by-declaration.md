### Fixed
- **A number in a function that returns your own type keeps the width the type declares.** `let level = Kept::new(3)` next to `struct Meter { level: Kept<int> }`, a `type` alias or an enum payload was emitted as an `i32` and did not compile (E0308), unless the type was called `Counter` or `SharedInt`. The declaration decides now, whatever the type is called.
