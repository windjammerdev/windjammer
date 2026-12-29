### Fixed
- **Interpreter: `{:5#?}` is now refused, and an unknown format type is told which ones there are.** `#` stands before the width (`{:#5?}`), so the compiled build has always refused `{:5#?}`; the interpreter printed it. `{:hex}` and other unknown types now name the known ones.
