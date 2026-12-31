### Fixed
- **Two literal texts compile.** A literal a closure gives to a function that declares `fn(..) -> string` is an owned text (`apply(|_| "four")`), and the empty default of `s.split(" ").next().unwrap_or("")` has the type of the pieces; before, rustc stopped on both.
