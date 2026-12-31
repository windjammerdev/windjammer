### Added
- **Changelog fragments.** A pull request adds `changelog.d/<name>.md` (a category header and one bullet) instead of editing `CHANGELOG.md`, so changelog edits no longer conflict; `scripts/wj/changelog_collect.wj` folds them into `[Unreleased]` at release time and `--check` validates their format.
