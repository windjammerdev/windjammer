# Claude Code skill pack

`wj new` writes this skill (and `AGENTS.md`) into every new project. For an existing project, run:

```bash
wj agent install
```

It writes `.claude/skills/windjammer/SKILL.md` and `AGENTS.md`, and running it again changes nothing. The skill is refreshed on every run; an `AGENTS.md` you have edited is kept unless you pass `--force`. Both files are embedded in the `wj` binary from `docs/agent/`, so they always match the installed version.

To install by hand instead, copy `SKILL.md` to `.claude/skills/windjammer/` (or `~/.claude/skills/windjammer/`).

## MCP server (for clients without a shell)

Claude Code reaches `wj` through the shell, which costs fewer tokens than MCP. Register the server when the client has no shell (Claude Desktop, IDE chat) or when you want `check_code`, `run_code`, `test_code`, `format_code`, `explain_error` and `docs_search` as typed tools. `check_code`, `run_code`, `test_code` and `explain_error` take either source text (`code`) or a `path` to a file or project directory. A relative `path` resolves against the server's working root, and a path that leaves the root (through `..` or a symlink) is refused. This check covers `path` arguments only; it is not a sandbox, and `run_code` and `test_code` run code with your permissions.

`wj mcp serve` starts the server over stdio. It needs the `windjammer-mcp` binary next to `wj` or on `PATH` (`cargo install --path crates/windjammer-mcp` from a checkout).

Claude Code, from the project folder:

```bash
claude mcp add windjammer -- wj mcp serve
```

Claude Desktop (`claude_desktop_config.json`); the desktop app has no project folder, so name the root:

```json
{
  "mcpServers": {
    "windjammer": {
      "command": "wj",
      "args": ["mcp", "serve", "--root", "/absolute/path/to/your/project"]
    }
  }
}
```

`SKILL.md` is checked by CI (`tests/agent_docs_test.rs`) against the real CLI surface.
