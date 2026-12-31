### Removed
- **`std::config` no longer declares `get`, `get_or`, `get_backend`, `has_backend` and `BackendConfig`.** No engine ever implemented them: `wj check` accepted a call, the build failed in rustc and the interpreter stopped at run time. `wj check` now reports WJ0002; load settings with `config::resolve_text` or `config::parse_flat`.
