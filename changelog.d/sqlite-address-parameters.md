### Fixed
- **Interpreter: SQLite reads the parameters of a `db.connect` address.** `?mode=bogus` opened the file as if nothing had been asked; it is an error now, as in the compiled program, and `cache` and `immutable` take effect.
