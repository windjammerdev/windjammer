# Changelog fragments

Do not edit `CHANGELOG.md` in a pull request. Add one file here instead, so two pull requests never touch the same lines.

Name it `changelog.d/<pr-number-or-short-slug>.md`. It holds a category header line and exactly one single-line bullet:

```
### Fixed
- **A one-line headline.** What changed and what a user sees now.
```

Categories: Added, Changed, Deprecated, Removed, Fixed, Security, Improved, Tests. A pull request with several user-visible changes adds several files.

Check your fragments (also run by the merge gate):

```
wj run --interpret scripts/wj/changelog_collect.wj --check
```

At release time the maintainers fold every fragment into `## [Unreleased]` of `CHANGELOG.md` (in file-name order, at the end of the matching category block) and delete them:

```
wj run --interpret scripts/wj/changelog_collect.wj
```

`--dry-run` prints the result without writing. The collector refuses to write when a fragment would be dropped. Its own test is `wj run --interpret scripts/wj/changelog_collect.wj --selftest` (`--selftest --mutant` drops a fragment on purpose and must fail).
