### Fixed
- **`to_f32s()` works on a lazy sequence in compiled programs.** `xs.map(|x| x * 0.5).to_f32s()` ran interpreted but failed to compile; it now gives the same `Vec<f32>` as on a list.
