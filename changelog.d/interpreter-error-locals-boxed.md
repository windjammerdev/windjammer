### Improved
- **Interpreter errors are smaller to pass around.** A runtime error keeps the failing frame's bindings behind one pointer, so every interpreter result that can fail is smaller and `clippy::result_large_err` no longer fires; reports and `--no-locals` read the same.
