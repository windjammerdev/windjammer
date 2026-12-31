# windjammer-mcp

Model Context Protocol server exposing Windjammer tools (check, run, test, format, docs search, explain error, and
code-intelligence tools) to AI assistants over stdio or HTTP (OAuth 2.0, see `src/oauth.rs`).

Architecture, invariants and entry points: [MODULE.md](MODULE.md). The tool list is `src/tools/catalog.rs`
(mirrored by `tools/manifest.json`, which a test keeps equal to the catalog). Behavior is defined by the code and its tests,
not by this file.

```bash
cargo build --release -p windjammer-mcp     # binary: windjammer-mcp (stdio by default)
cargo test -p windjammer-mcp
```

`wj mcp serve [--root DIR]` starts this server over stdio. `check_code`, `run_code`, `test_code` and `explain_error` take `code`
(source text) or `path` (a file or project directory). Paths resolve against the working root (`WJ_MCP_ROOT`, else the current
directory) and are refused when they leave it, through `..` or a symlink. The root checks `path` arguments only; it is not a sandbox, and the tools run Windjammer code with your permissions.
