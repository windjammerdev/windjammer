### Fixed
- **Compiled programs may use a built-in's name for their own thing.** A closure in a local or parameter called `todo`, `vec` or `println`, an own function `format` in a `match` arm, and an own method `collect` were compiled as the built-in; they now do what `wj run --interpret` does.
