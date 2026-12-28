### Fixed
- **Your own types and methods with a std name work in JavaScript and Go output.** A program's own `Set`, `Map`, `Box`, `Arena`, `Result` or `into` method was taken for std's when compiling to JavaScript or Go (a wrong result or a failed build); both now use the declaration, like the interpreter.
