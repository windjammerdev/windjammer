### Fixed
- **A number in a method that returns `Self` keeps the width the type declares.** `let level = Kept::new(3)` in `fn made() -> Self` was emitted as an `i32` where the same method written `-> Grid` was right, and the build failed (E0308). A plain `let n = 3` that ends up in the returned type one level down gets that width too.
