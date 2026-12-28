# Changelog fragments

A change that users see adds one new file here instead of editing `CHANGELOG.md`, so two pull requests never touch the same lines.

Name it for the change (`changelog.d/hot-reload-baseline.md`). The first line is the section heading, then the bullets:

    ### Fixed
    - **`wj run --hot` no longer loses an edit made right after start.** Why it matters, in one or two sentences.

Headings: `### Added`, `### Changed`, `### Fixed`, `### Removed`, `### Tests`, `### Improved`.

Check fragments: `wj run --interpret --allow 'fs.read=**' scripts/changelog_assemble.wj --check`

At release, `scripts/changelog_assemble.wj --write` folds every fragment into the `Unreleased` section of `CHANGELOG.md` and deletes them (run it with `--allow "fs.write=$PWD/CHANGELOG.md" --allow "fs.write=$PWD/changelog.d/**"`); `--print` shows the result without writing.
