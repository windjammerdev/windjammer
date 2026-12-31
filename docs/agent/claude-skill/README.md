# Claude Code skill pack

`wj new` writes this skill (and `AGENTS.md`) into every new project. For an existing project, run:

```bash
wj agent install
```

It writes `.claude/skills/windjammer/SKILL.md` and `AGENTS.md`, and running it again changes nothing. The skill is refreshed on every run; an `AGENTS.md` you have edited is kept unless you pass `--force`. Both files are embedded in the `wj` binary from `docs/agent/`, so they always match the installed version.

To install by hand instead, copy `SKILL.md` to `.claude/skills/windjammer/` (or `~/.claude/skills/windjammer/`).

Optionally (IDE use; the shell commands `wj docs` and `wj explain` cost fewer tokens) register the MCP server so the agent can call `check_code`, `run_code`, `test_code`, `format_code`,
`explain_error` and `docs_search` directly:

```bash
claude mcp add windjammer -- windjammer-mcp
```

`SKILL.md` is checked by CI (`tests/agent_docs_test.rs`) against the real CLI surface.

The signature block in `SKILL.md` (between the `skill-signatures` markers) is generated, never edited by hand. `signatures.txt` lists which entries of `agent_index/builtins.txt`, the index `wj docs` serves, the skill teaches; after changing either file run `wj run --interpret scripts/wj/skill_signatures.wj --write`. `--check` fails when the block is stale or a taught signature differs from `docs/std_surface.toml`, and `tests/agent_index_builtins_coverage_test.rs` fails when a taught form is not registered by the interpreter.
