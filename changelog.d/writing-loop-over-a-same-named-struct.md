### Fixed
- **A writing loop goes by the struct its module means.** When two modules declare a struct of the same name, `for p in mut ps` in the interpreter read the fields of the wrong one, so a failed run could list a value that was never stored. A loop over the program's own `Vec` is refused again instead of running over an index.
