### Fixed
- **Test compile memory: `--out` default and unwritable output.** `scripts/ci/test-target-memory.sh measure` and `run` now default `--out` to cargo's target directory (`CARGO_TARGET_DIR`, else `cargo metadata`), creating it when missing, and stop with exit 2 when the file cannot be written instead of measuring into nothing.
