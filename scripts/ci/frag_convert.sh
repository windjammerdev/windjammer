#!/usr/bin/env bash
# Moves a queued PR's edits to the old single-file lists into the fragment folders, after the PR merged this trunk.
#   frag_convert.sh PR_HEAD_REF [PR_BASE_REF]
# PR_BASE_REF defaults to the merge-base of PR_HEAD_REF with HEAD's trunk side (the state the PR started from).
# For each old file the PR changed (docs/heuristic-allowlist.toml, .config/known-test-failures.txt,
# .config/publish-baseline.txt) the script compares the old file at PR base and PR head, then applies the difference to
# the fragment folder in the working tree: an added or changed row writes its fragment (with its `# ratchet-raise` or
# `# owner` comment), a removed row deletes it. It does not touch the old files (the merge already removed them).
# Run it after `git merge origin/next/v0.50.0` resolved by taking the trunk side of the old files.
set -eu
head_ref=${1:?usage: frag_convert.sh PR_HEAD_REF [PR_BASE_REF]}
base_ref=${2:-$(git merge-base "$head_ref" origin/next/v0.50.0)}
root=$(git rev-parse --show-toplevel); cd "$root"
show() { git show "$1:$2" 2>/dev/null || true; }

# allowlist rows: section TAB key TAB value TAB marker-line (marker may be empty)
rows() {
  awk -F'\t' '
    /^\[/ { sec=$0; gsub(/[\[\]]/, "", sec); mark=""; next }
    /^# ratchet-raise / { mark=$0; next }
    /^"/ { i=index($0, "\" = "); key=substr($0, 2, i-2); val=substr($0, i+4); printf "%s\t%s\t%s\t%s\n", sec, key, val, mark; mark=""; next }
  '
}

n_add=0; n_del=0
f=docs/heuristic-allowlist.toml
if ! git diff --quiet "$base_ref" "$head_ref" -- "$f" 2>/dev/null; then
  show "$base_ref" "$f" | rows | LC_ALL=C sort > "${TMPDIR:-/tmp}/fc_old.$$"
  show "$head_ref" "$f" | rows | LC_ALL=C sort > "${TMPDIR:-/tmp}/fc_new.$$"
  # removed or changed rows: delete the fragment (a changed row is rewritten below)
  LC_ALL=C comm -23 "${TMPDIR:-/tmp}/fc_old.$$" "${TMPDIR:-/tmp}/fc_new.$$" | while IFS="$(printf '\t')" read -r sec key val mark; do
    rm -f "docs/heuristic-allowlist.d/$sec/$key.toml"
  done
  LC_ALL=C comm -13 "${TMPDIR:-/tmp}/fc_old.$$" "${TMPDIR:-/tmp}/fc_new.$$" | while IFS="$(printf '\t')" read -r sec key val mark; do
    p="docs/heuristic-allowlist.d/$sec/$key.toml"; mkdir -p "$(dirname "$p")"
    { [ -z "$mark" ] || printf '%s\n' "$mark"; printf '%s."%s" = %s\n' "$sec" "$key" "$val"; } > "$p"
    echo "wrote $p"
  done
  rm -f "${TMPDIR:-/tmp}/fc_old.$$" "${TMPDIR:-/tmp}/fc_new.$$"
fi

# name lists: known failures keep their `# owner:` comment, the publish baseline is the bare name
names() { # prints: name TAB comment
  awk '/^#/ { c=$0; next } /^[[:space:]]*$/ { c=""; next } { printf "%s\t%s\n", $0, c; c="" }'
}
convert_names() { # file dir
  f=$1; d=$2
  git diff --quiet "$base_ref" "$head_ref" -- "$f" 2>/dev/null && return 0
  show "$base_ref" "$f" | names | LC_ALL=C sort > "${TMPDIR:-/tmp}/fc_old.$$"
  show "$head_ref" "$f" | names | LC_ALL=C sort > "${TMPDIR:-/tmp}/fc_new.$$"
  LC_ALL=C comm -23 "${TMPDIR:-/tmp}/fc_old.$$" "${TMPDIR:-/tmp}/fc_new.$$" | while IFS="$(printf '\t')" read -r name c; do
    rm -f "$d/$(printf '%s' "$name" | sed 's/::/./g').txt"
  done
  LC_ALL=C comm -13 "${TMPDIR:-/tmp}/fc_old.$$" "${TMPDIR:-/tmp}/fc_new.$$" | while IFS="$(printf '\t')" read -r name c; do
    p="$d/$(printf '%s' "$name" | sed 's/::/./g').txt"; mkdir -p "$d"
    { [ -z "$c" ] || printf '%s\n' "$c"; printf '%s\n' "$name"; } > "$p"
    echo "wrote $p"
  done
  rm -f "${TMPDIR:-/tmp}/fc_old.$$" "${TMPDIR:-/tmp}/fc_new.$$"
}
convert_names .config/known-test-failures.txt .config/known-test-failures.d
convert_names .config/publish-baseline.txt .config/publish-baseline.d
