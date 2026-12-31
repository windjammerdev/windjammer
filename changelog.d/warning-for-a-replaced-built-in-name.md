### Added
- **W0022: a program declares a name that is always available.** An own `println`, `assert`, `Option`, `HashMap` and the like replaces the built-in one wherever it is in scope, and `wj check`, `wj build`, `wj test` and `wj run` say so once, at the declaration. `--no-lint` hides it in a build and an interpreted run.
