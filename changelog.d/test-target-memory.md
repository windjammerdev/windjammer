### Added
- **Test compile memory ratchet.** `scripts/ci/test-target-memory.sh run` measures the peak memory of each compile of `cargo test --no-run` and fails when one goes above its ceiling in `scripts/ci/test-target-memory-ceilings.txt`; `--selftest` holds its must-fail cases.
