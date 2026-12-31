### Fixed
- **A text literal reaches a program's own function that shares its name with a std one.** `strings::split("ab", "-")`, `fs::write("a", "b")` and `Connection::query("select", ..)` of the program's own modules and types were refused in the generated Rust (E0308), because the literal was passed the way std takes it.
