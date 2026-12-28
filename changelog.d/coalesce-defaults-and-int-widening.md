### Fixed
- **Three programs that ran interpreted but did not compile now do.** `xs.find(p) ?? d`, `xs.first() ?? d` and the other element lookups on a list take a default of their own (rustc E0308), `text.parse::<T>() ?? d` takes a computed default such as `-1.0` (E0593), and an integer is widened where a wider integer type is declared, as in `let k: int = (h as u32) >> 28` (E0308).
