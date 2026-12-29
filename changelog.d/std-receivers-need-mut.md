### Fixed
- **`let` without `mut` is refused for a std value that a method changes, before the program runs.** `let s = TcpStream::connect(addr)?` followed by `s.write_str(..)` ran under `wj run` and failed in the compiled build with a rustc error. `wj check`, `wj run` and `wj build` now all report `WJ0051`, and `wj fix` adds the `mut`.
