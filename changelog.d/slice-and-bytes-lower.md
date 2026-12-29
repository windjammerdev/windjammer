### Fixed
- **Two replacements of removed string methods build in every place.** `body = raw[1..]`, where `body` started as another name for trimmed text, and `let b = text.bytes().collect()` in a function that returns a list of strings failed inside the generated Rust.
