### Fixed
- **`wj fmt` keeps a `'\u{e9}'` char literal in one piece.** It used to write `'\u { e9 } '`, which no longer compiled.
