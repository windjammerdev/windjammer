### Fixed
- **A misspelled mode is an error, not the default.** `wj run --caps` and `WJ_CAPS` refuse a mode they do not know and list `enforce`, `warn` and `off`; before, `--caps warm` ran as `enforce` without a word. `WJ_TEST_ENGINE` refuses an engine it does not know, and `--replay` refuses a log that holds an unknown kind of error.
