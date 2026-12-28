### Fixed
- **Methods that return `&mut T` change the original value in JavaScript and Go output.** `pool.slot(1).x = 50` now writes into `pool`; before, JavaScript changed a copy and the Go output did not build. A method whose body does more than name the place it returns is a compile error on those targets instead of a silent copy.
