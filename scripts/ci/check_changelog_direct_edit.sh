#!/usr/bin/env bash
# Fails when the branch changes CHANGELOG.md directly. A pull request adds one changelog.d/<slug>.md fragment instead
# (changelog.d/README.md), so two PRs never touch the same CHANGELOG.md lines.
#   check_changelog_direct_edit.sh [BASE]     BASE defaults to $WJ_RATCHET_BASE, else the merge-base with the trunk
# A release fold is allowed: the diff then also deletes changelog.d fragments (the collector folds and deletes them).
# Exit: 0 clean, 1 CHANGELOG.md edited directly, 2 no base found.
set -u
cd "$(dirname "$0")/../.."
base=${1:-${WJ_RATCHET_BASE:-}}
if [ -z "$base" ]; then
  for ref in origin/next/v0.50.0 backup/next/v0.50.0 origin/main backup/main; do
    if b=$(git merge-base HEAD "$ref" 2>/dev/null); then base=$b; break; fi
  done
fi
[ -n "$base" ] || { echo "no merge-base with the trunk: fetch it or pass BASE" >&2; exit 2; }
git rev-parse --verify -q "$base^{commit}" >/dev/null || { echo "BASE $base is not a commit here" >&2; exit 2; }
status=$(git diff --name-status "$base" HEAD -- CHANGELOG.md)
[ -n "$status" ] || { echo "ok: CHANGELOG.md is unchanged against $base"; exit 0; }
if git diff --no-renames --name-status "$base" HEAD -- changelog.d | grep -q '^D'; then
  echo "ok: CHANGELOG.md changed together with deleted changelog.d fragments (a release fold)"
  exit 0
fi
echo "CHANGELOG.md is edited directly. Add changelog.d/<slug>.md (a '### Category' line and one '- ' bullet) and leave"
echo "CHANGELOG.md alone; see changelog.d/README.md."
exit 1
