#!/usr/bin/env bash
# Decide whether a review approval carries from an approved head to a new head
# after a trunk merge: compare the stable patch-id of the PR's own change
# against its old base with the patch-id of the new head against current trunk.
#
# Usage: scripts/patch-id-carry.sh [--exclude PATHSPEC]... OLD_HEAD NEW_HEAD [TRUNK]
#   TRUNK defaults to origin/next/v0.50.0. --exclude is repeatable (default .config).
# Output: "CARRY patch-id=<12 hex>"  exit 0  (same change)
#         "DIFFERS old=<id> new=<id>" plus range-diff or file list, exit 1
#         any git or usage error, exit 2 (fail closed)
# Excluded paths are not part of the comparison; their changed lines are listed.
set -u
export GIT_NO_REPLACE_OBJECTS=1

die() { echo "ERROR: $*" >&2; exit 2; }

excludes=()
args=()
while [ $# -gt 0 ]; do
  case "$1" in
    --exclude) [ $# -ge 2 ] || die "--exclude needs a pathspec"; excludes+=("$2"); shift 2 ;;
    -h|--help) sed -n '2,11p' "$0"; exit 0 ;;
    *) args+=("$1"); shift ;;
  esac
done
[ "${#args[@]}" -ge 2 ] && [ "${#args[@]}" -le 3 ] || die "usage: $0 [--exclude PATHSPEC]... OLD_HEAD NEW_HEAD [TRUNK]"
[ "${#excludes[@]}" -gt 0 ] || excludes=(.config)
old_in=${args[0]}
new_in=${args[1]}
trunk_in=${args[2]:-origin/next/v0.50.0}

g() { git "$@"; }

old=$(g rev-parse --verify --quiet "${old_in}^{commit}") || die "unknown commit: $old_in"
new=$(g rev-parse --verify --quiet "${new_in}^{commit}") || die "unknown commit: $new_in"
trunk=$(g rev-parse --verify --quiet "${trunk_in}^{commit}") || die "unknown trunk: $trunk_in"
base=$(g merge-base "$old" "$trunk") || die "no merge-base between $old_in and $trunk_in"
[ -n "$base" ] || die "empty merge-base"

specs=(.)
for e in "${excludes[@]}"; do specs+=(":(exclude)$e"); done

# Capture every diff into a variable (never pipe a writer into grep -q).
old_diff=$(g diff --no-color --no-ext-diff "$base" "$old" -- "${specs[@]}") || die "git diff failed (old)"
new_diff=$(g diff --no-color --no-ext-diff "$trunk" "$new" -- "${specs[@]}") || die "git diff failed (new)"

pid() {
  local out
  if [ -z "$1" ]; then echo "000000000000"; return 0; fi
  out=$(printf '%s\n' "$1" | g patch-id --stable) || return 1
  [ -n "$out" ] || return 1
  set -- $out
  printf '%s\n' "${1:0:12}"
}
old_id=$(pid "$old_diff") || die "patch-id failed (old)"
new_id=$(pid "$new_diff") || die "patch-id failed (new)"

# Changed lines under the excluded paths, reported separately.
ex_specs=()
for e in "${excludes[@]}"; do ex_specs+=("$e"); done
changed_lines() { # $1=from $2=to
  local d
  d=$(g diff --no-color --no-ext-diff "$1" "$2" -- "${ex_specs[@]}") || return 1
  printf '%s\n' "$d" | grep -E '^(\+\+\+ |--- |[-+])' | grep -vE '^(\+\+\+|---) ' || true
}
ex_old=$(changed_lines "$base" "$old") || die "git diff failed (excluded old)"
ex_new=$(changed_lines "$trunk" "$new") || die "git diff failed (excluded new)"

report_excluded() {
  if [ -n "$ex_old$ex_new" ]; then
    echo "EXCLUDED (${excludes[*]}) changed lines, not compared:"
    printf '%s\n' "$ex_old" | sed '/^$/d; s/^/  old: /'
    printf '%s\n' "$ex_new" | sed '/^$/d; s/^/  new: /'
  else
    echo "EXCLUDED (${excludes[*]}): no changes"
  fi
}

if [ "$old_id" = "$new_id" ]; then
  echo "CARRY patch-id=$old_id"
  report_excluded
  exit 0
fi

echo "DIFFERS old=$old_id new=$new_id"
if rd=$(g range-diff "$base..$old" "$trunk..$new" 2>/dev/null) && [ -n "$rd" ]; then
  echo "range-diff:"
  printf '%s\n' "$rd"
else
  echo "differing files:"
  of=$(g diff --name-only "$base" "$old" -- "${specs[@]}") || die "git diff failed (names old)"
  nf=$(g diff --name-only "$trunk" "$new" -- "${specs[@]}") || die "git diff failed (names new)"
  { printf '%s\n' "$of" | sed '/^$/d; s/^/old: /'; printf '%s\n' "$nf" | sed '/^$/d; s/^/new: /'; }
fi
report_excluded
exit 1
