### Tests
- **Repo `.wj` scripts resolve against the current std.** `tests/repo_wj_scripts_resolve_test.rs` runs `wj check` on every `.wj` program under `scripts/`, `tools/` and the bench drivers and fails, naming file, line and item, when one calls a std function std no longer provides, so a std change that breaks a script is caught in the pull request that makes it.
