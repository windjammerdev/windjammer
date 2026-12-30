### Fixed
- **Interpreter: an unknown format type is refused with the ones there are.** `{:hex}` now names the known format types, and `{:5#?}`, which the compiled build refuses because `#` stands before the width, is refused by the interpreter too.
