### Fixed
- **A call that borrows a value mutably for one argument can use it again in a later argument.** `rand_point(rng, 6, rng.below(4) as f32)` and `rng.skip(rng.below(10))` were emitted with two live mutable borrows (rustc E0499); the later arguments are now evaluated first, left to right as the interpreter does, and calls on different values are emitted unchanged.
