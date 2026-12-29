### Fixed
- **The replacements of removed string methods build in every place.** Three programs failed inside the generated Rust: `body = raw[1..]`, where `body` started as another name for trimmed text; `let b = text.bytes().collect()` in a function that returns a list of strings; and a slice as one arm of a `match`, such as `Some(i) => s[i..n]` beside `None => s` or `None => ""`.
