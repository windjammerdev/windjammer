### Fixed
- **A `process` grant matches the whole program that is executed**, the same in `wj check`, `wj run --interpret` and compiled builds: a name covers only that name, and a program with a `/`, `\` or `:` in it needs a grant for that exact path. In the interpreter `process::run_with_args` now takes one literal program, as compiled builds do: it never splits it or uses a shell.
