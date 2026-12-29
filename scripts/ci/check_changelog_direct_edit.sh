#!/usr/bin/env bash
# Fails when the branch changes CHANGELOG.md directly. A pull request adds one changelog.d/<slug>.md fragment instead
# (changelog.d/README.md), so two PRs never touch the same CHANGELOG.md lines.
#   check_changelog_direct_edit.sh [BASE]     BASE defaults to $WJ_RATCHET_BASE, else the merge-base with the trunk
# A release fold is allowed, and only a fold: the diff deletes changelog.d fragments, removes no CHANGELOG.md line,
# and every line it adds to CHANGELOG.md is blank, a `### <Category>` header, or a bullet of a deleted fragment
# (each fragment bullet used once). That is exactly what scripts/wj/changelog_collect.wj writes.
# Exit: 0 clean, 1 CHANGELOG.md edited directly, 2 no base found or git failed.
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
fail_git() { echo "git failed: $*" >&2; exit 2; }
status=$(git diff --name-status "$base" HEAD -- CHANGELOG.md) || fail_git "diff CHANGELOG.md"
[ -n "$status" ] || { echo "ok: CHANGELOG.md is unchanged against $base"; exit 0; }

direct() {
  echo "CHANGELOG.md is edited directly ($1). Add changelog.d/<slug>.md (a '### Category' line and one '- ' bullet)"
  echo "and leave CHANGELOG.md alone; see changelog.d/README.md."
  exit 1
}

tmp=$(mktemp -d "${TMPDIR:-/tmp}/wj-changelog-gate.XXXXXX") || fail_git "mktemp"
trap 'rm -rf "$tmp"' EXIT
# Bullets of the fragments this diff deletes, read at the base.
git diff --no-renames --diff-filter=D --name-only -z "$base" HEAD -- changelog.d >"$tmp/deleted" || fail_git "diff changelog.d"
: >"$tmp/bullets"
while IFS= read -r -d '' f; do
  [ "${f##*/}" = README.md ] && continue
  git show "$base:$f" >"$tmp/frag" || fail_git "show $base:$f"
  grep -E '^- ' "$tmp/frag" >>"$tmp/bullets" || true
done <"$tmp/deleted"
[ -s "$tmp/bullets" ] || direct "no changelog.d fragment is folded in the same diff"

git diff --no-renames -U0 "$base" HEAD -- CHANGELOG.md >"$tmp/diff" || fail_git "diff -U0 CHANGELOG.md"
# Lines after the first hunk header: '-' removed, '+' added (the file header lines come before it).
awk 'h && /^-/ { print substr($0, 2) > r } h && /^\+/ { print substr($0, 2) > a } /^@@/ { h = 1 }' \
  r="$tmp/removed" a="$tmp/added" "$tmp/diff" || fail_git "read the CHANGELOG.md diff"
touch "$tmp/removed" "$tmp/added"
if [ -s "$tmp/removed" ]; then
  direct "a fold only adds lines; removed: $(head -n 1 "$tmp/removed")"
fi
other=$(grep -vE '^(- |### [A-Za-z]+$|$)' "$tmp/added" | head -n 1)
[ -z "$other" ] || direct "a fold adds only blank lines, '### Category' headers and fragment bullets; added: $other"
grep -E '^- ' "$tmp/added" | LC_ALL=C sort >"$tmp/added_bullets"
LC_ALL=C sort "$tmp/bullets" >"$tmp/frag_bullets"
extra=$(LC_ALL=C comm -23 "$tmp/added_bullets" "$tmp/frag_bullets" | head -n 1)
[ -z "$extra" ] || direct "this bullet comes from no deleted fragment: $extra"
echo "ok: CHANGELOG.md only gains the bullets of the changelog.d fragments this diff deletes (a release fold)"
exit 0
