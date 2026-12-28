### Changed
- **Release notes are written as fragments.** A user-visible change adds one file under `changelog.d/` instead of editing `CHANGELOG.md`, so two pull requests no longer conflict on the same lines (it was the file that blocked the most open pull requests). `scripts/changelog_assemble.wj` checks the fragments and folds them into the `Unreleased` section at release.
