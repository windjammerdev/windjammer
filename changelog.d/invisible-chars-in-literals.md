### Fixed
- **Text-direction characters and the byte order mark work in a string literal on every target.** A program with `"\u{202e}"` was refused by rustc, and one with `"\u{feff}"` by Go; both ran interpreted. The generated code now writes them as escapes.
