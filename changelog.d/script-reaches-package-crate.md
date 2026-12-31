### Fixed
- **A script inside a package runs in the package's crate.** `wj run tests/t.wj` with `use crate::world::World` now loads every module of the package's crate, so `impl World { .. }` or `impl Display for World` declared in a module the script never names is found. `wj check tests/t.wj` checks the same files, so the checker and the interpreter agree.
