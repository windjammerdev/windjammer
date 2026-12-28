### Fixed
- **Interpreter: `isqrt()` of a negative number stops the program.** It never finished, and neither did `isqrt()` of the largest `i128`; now it is the panic of the compiled program.
