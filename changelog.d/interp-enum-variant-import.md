### Fixed
- **`use C::C` next to `enum C { C(int) }` runs in the interpreter.** The variant import is bound by its declaration, so `wj run --interpret` no longer hangs on a variant named like its enum, `use E::*` binds an enum's variants instead of crashing, and an outside `use log::log` binds `log::log` instead of `log::log::log`.
