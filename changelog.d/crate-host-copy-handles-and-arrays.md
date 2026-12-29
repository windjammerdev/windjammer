### Added
- **Interpreted crate calls take `@copy` handles and fixed-size arrays.** A `.wji` type marked `@copy` stays usable after a by-value call (the crate host copies it, as the compiled build does), and `[T; N]` crosses in both directions with its length checked.
