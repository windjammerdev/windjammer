### Fixed
- **Go and JavaScript builds keep a program's own names apart from the target's.** `len` beside `len_`, a type called `Option` or `Tuple2` (Go), a field called `default` or `this` and a method called `constructor` (JavaScript) now build and run; before, the generated program did not compile or load.
