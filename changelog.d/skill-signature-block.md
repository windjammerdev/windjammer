### Improved
- **The `windjammer` agent skill copies its std signatures from the compiler.** The signature block in `SKILL.md` is generated from `agent_index/builtins.txt` by `scripts/wj/skill_signatures.wj`, and a test fails when a taught form is renamed or removed without the skill being regenerated.
