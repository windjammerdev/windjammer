### Improved
- **Compiler scans the stdlib for string constants once per process.** The scan used to rerun for every generated file, which made reducing a 100-file program take close to an hour in debug builds; it now runs once and the result is reused.
