### Fixed
- **Interpreter: `From` picks the impl whose source type the value has.** With several impls, a map or a set took the first one, whatever it was for, and `Vec<int>` and `Vec<string>`, `Option<int>` and `Option<string>`, or tuples of two and three were not told apart. An empty list and `None` still take the first impl of their kind.
