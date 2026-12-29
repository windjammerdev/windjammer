#!/usr/bin/env bash
# Decide whether a review approval carries from an approved head to a new head
# after a trunk merge. CARRY is decided by trees: the clean merge of the approved
# change onto trunk (git merge-tree) must equal NEW_HEAD outside the excluded
# paths. The patch-ids of the two changes are shown as labels only (patch-id
# ignores hunk positions, so it must never decide).
#
# Usage: scripts/patch-id-carry.sh [--exclude PATHSPEC]... OLD_HEAD NEW_HEAD [TRUNK]
#   TRUNK defaults to origin/next/v0.50.0 and must be the freshly fetched trunk
#   tip (a stale TRUNK hides changes that already sit under it). NEW_HEAD must
#   contain TRUNK.
#   --exclude is repeatable (default .config). It names a literal path relative
#   to the repository top level, whatever the current directory; globs and
#   pathspec magic (any of * ? [ \ or a leading :) exit 2. A trailing / is
#   stripped. Excludes are meant for
#   config roots only: an excluded path is never compared, so excluding code
#   hides it from the decision. A type change at an excluded path (directory,
#   file, symlink) counts as DIFFERS.
# Output: "CARRY patch-id=<12 hex> new=<12 hex>"  exit 0  (same change; the
#           ids are labels and may differ when hunk positions moved)
#         "DIFFERS old=<id> new=<id>" plus range-diff or file list, exit 1
#         usage error, git error, merge conflict, merge bases that disagree,
#         empty approved change, git older than 2.42: exit 2
# Whitespace counts (git patch-id --verbatim needs git 2.40; merge-tree
# --attr-source needs 2.42, so that is the minimum; older git exits 2 instead of
# falling back to the whitespace-blind --stable).
# Excluded paths are not compared; their changed lines and names are listed.
set -u
export GIT_NO_REPLACE_OBJECTS=1
# Caller pathspec switches would change what the excludes match.
unset GIT_ICASE_PATHSPECS GIT_GLOB_PATHSPECS GIT_NOGLOB_PATHSPECS GIT_LITERAL_PATHSPECS

die() { echo "ERROR: $*" >&2; exit 2; }

excludes=()
args=()
while [ $# -gt 0 ]; do
  case "$1" in
    --exclude) [ $# -ge 2 ] || die "--exclude needs a pathspec"; excludes+=("$2"); shift 2 ;;
    -h|--help) awk 'NR>1 && /^#/{print; next} NR>1{exit}' "$0"; exit 0 ;;
    *) args+=("$1"); shift ;;
  esac
done
[ "${#args[@]}" -ge 2 ] && [ "${#args[@]}" -le 3 ] || die "usage: $0 [--exclude PATHSPEC]... OLD_HEAD NEW_HEAD [TRUNK]"
[ "${#excludes[@]}" -gt 0 ] || excludes=(.config)
for i in "${!excludes[@]}"; do
  e=${excludes[$i]}
  while [ "${#e}" -gt 1 ] && [ "${e%/}" != "$e" ]; do e=${e%/}; done
  excludes[$i]=$e
  case "$e" in
    ''|:*|*'*'*|*'?'*|*'['*|*'\'*) die "--exclude takes a literal config path, not a glob or pathspec magic: '$e'" ;;
  esac
done
old_in=${args[0]}
new_in=${args[1]}
trunk_in=${args[2]:-origin/next/v0.50.0}

g() { git "$@"; }

ver=$(g --version) || die "cannot run git"
set -- $(printf '%s\n' "$ver" | sed 's/[^0-9.]*\([0-9][0-9]*\)\.\([0-9][0-9]*\).*/\1 \2/')
[ "$#" -eq 2 ] || die "cannot parse git version: $ver"
if [ "$1" -lt 2 ] || { [ "$1" -eq 2 ] && [ "$2" -lt 42 ]; }; then
  die "git 2.42 or newer is required (merge-tree --attr-source; patch-id --verbatim) (found: $ver)"
fi

top=$(g rev-parse --show-toplevel) || die "not inside a git repository"
cd "$top" || die "cannot enter $top"

old=$(g rev-parse --verify --quiet "${old_in}^{commit}") || die "unknown commit: $old_in"
new=$(g rev-parse --verify --quiet "${new_in}^{commit}") || die "unknown commit: $new_in"
trunk=$(g rev-parse --verify --quiet "${trunk_in}^{commit}") || die "unknown trunk: $trunk_in"
g merge-base --is-ancestor "$trunk" "$new"
rc=$?
if [ "$rc" -eq 1 ]; then die "NEW_HEAD $new_in does not contain TRUNK $trunk_in (merge trunk first)"; fi
[ "$rc" -eq 0 ] || die "git merge-base --is-ancestor failed (rc=$rc)"
base=$(g merge-base "$old" "$trunk") || die "no merge-base between $old_in and $trunk_in"
[ -n "$base" ] || die "empty merge-base"
bases=$(g merge-base --all "$old" "$trunk") || die "git merge-base --all failed"
# The single $base drives the labels and reports below (the approved diff, its
# patch-id, the excluded-path report, the range-diff). The decision itself
# exits 2 unless every merge base gives the same merged tree, so $base is
# trusted only where all bases agree.

DOPTS=(--no-color --no-renames --no-textconv --no-ext-diff --diff-algorithm=myers -U3 --inter-hunk-context=0 --no-indent-heuristic --src-prefix=a/ --dst-prefix=b/)
specs=(':(top)')
for e in "${excludes[@]}"; do specs+=(":(top,exclude)$e"); done

# Capture every diff into a variable (never pipe a writer into grep -q).
old_diff=$(g diff "${DOPTS[@]}" --binary "$base" "$old" -- "${specs[@]}") || die "git diff failed (old)"
new_diff=$(g diff "${DOPTS[@]}" --binary "$trunk" "$new" -- "${specs[@]}") || die "git diff failed (new)"
if [ -z "$old_diff" ]; then
  die "approved head $old_in has no change outside the excluded paths; nothing to carry"
fi

pid() {
  local out
  out=$(printf '%s\n' "$1" | g patch-id --verbatim) || return 1
  [ -n "$out" ] || { echo "patch-id printed nothing" >&2; return 1; }
  set -- $out
  printf '%s\n' "${1:0:12}"
}
old_id=$(pid "$old_diff") || die "patch-id failed (old)"
if [ -z "$new_diff" ]; then new_id=empty; else new_id=$(pid "$new_diff") || die "patch-id failed (new)"; fi

# The decision: clean merge of the approved change onto trunk, compared to NEW.
# Merge attributes would let a conflict merge "cleanly": ignore tracked
# .gitattributes (empty attr source), the user-level and system attribute
# files, and refuse a local info/attributes file.
info_attr=$(g rev-parse --git-path info/attributes) || die "git rev-parse failed"
if [ -s "$info_attr" ]; then die "local $info_attr is set; it can change merge results, remove it"; fi
empty_tree=$(g hash-object -t tree /dev/null) || die "git hash-object failed"
# The reviewer's own merge settings must not change the merged tree either:
# renormalize (with autocrlf) rewrites line endings, renames=false turns a
# rename/delete into a clean merge, directoryRenames moves new files, and a low
# renameLimit disables rename detection. Explicit merge.* values also win over
# the diff.renames and diff.renameLimit fallbacks.
MERGE_PINS=(-c merge.renormalize=false -c merge.renames=true -c merge.directoryRenames=conflict -c merge.renameLimit=7000)
mt() { GIT_ATTR_NOSYSTEM=1 g -c core.attributesFile=/dev/null "${MERGE_PINS[@]}" --attr-source="$empty_tree" merge-tree --write-tree "$@"; }
# Criss-cross history has several merge bases. The virtual base (no
# --merge-base) and each single base can merge differently, and the approved
# diff shows only one of them, so every merge must give the same tree.
mt_tree=
for b in "" $bases; do
  if [ -z "$b" ]; then mt_out=$(mt "$trunk" "$old"); else mt_out=$(mt --merge-base="$b" "$trunk" "$old"); fi
  mt_rc=$?
  if [ "$mt_rc" -eq 1 ]; then die "approved change does not merge cleanly onto $trunk_in"; fi
  [ "$mt_rc" -eq 0 ] || die "git merge-tree failed (rc=$mt_rc)"
  t=$(printf '%s\n' "$mt_out" | sed -n '1p')
  [ -n "$t" ] || die "git merge-tree printed no tree"
  if [ -z "$mt_tree" ]; then mt_tree=$t
  elif [ "$t" != "$mt_tree" ]; then die "merge bases disagree: merging the approved change onto $trunk_in gives different trees per merge base; review by hand"
  fi
done
g diff --quiet "${DOPTS[@]}" "$mt_tree" "$new" -- "${specs[@]}"
same_rc=$?
[ "$same_rc" -le 1 ] || die "git diff failed (tree compare, rc=$same_rc)"

# A type change (directory, file, symlink) at an excluded root is not carried.
mode_of() { # $1=commit $2=path: first ls-tree field, exec bit folded away
  local l
  l=$(g ls-tree "$1" -- "$2") || return 1
  set -- $l
  case "${1:-none}" in 100755) echo 100644 ;; *) echo "${1:-none}" ;; esac
}
for e in "${excludes[@]}"; do
  m1=$(mode_of "$trunk" "$e") || die "git ls-tree failed"
  m2=$(mode_of "$new" "$e") || die "git ls-tree failed"
  if [ "$m1" != "$m2" ]; then same_rc=1; fi
done

# Changed lines and names under the excluded paths, reported separately.
ex_specs=()
for e in "${excludes[@]}"; do ex_specs+=(":(top)$e"); done
excluded_report() { # $1=from $2=to
  local d lines names
  d=$(g diff "${DOPTS[@]}" "$1" "$2" -- "${ex_specs[@]}") || return 1
  lines=$(printf '%s\n' "$d" | awk '/^diff --git/{h=1;next} /^@@/{h=0;next} !h && /^[-+]/{print}') || return 1
  names=$(g diff "${DOPTS[@]}" --name-status "$1" "$2" -- "${ex_specs[@]}") || return 1
  printf '%s\n' "$names" | sed '/^$/d; s/[[:space:]][[:space:]]*/ /g; s/^/  file: /'
  printf '%s\n' "$lines" | sed '/^$/d; s/^/  line: /'
}
ex_old=$(excluded_report "$base" "$old") || die "git diff failed (excluded old)"
ex_new=$(excluded_report "$trunk" "$new") || die "git diff failed (excluded new)"

report_excluded() {
  if [ -n "$ex_old$ex_new" ]; then
    echo "EXCLUDED (${excludes[*]}) not compared; changes:"
    printf '%s\n' "$ex_old" | sed '/^$/d; s/^/  old/'
    printf '%s\n' "$ex_new" | sed '/^$/d; s/^/  new/'
  else
    echo "EXCLUDED (${excludes[*]}): no changes"
  fi
}

if [ "$same_rc" -eq 0 ]; then
  echo "CARRY patch-id=$old_id new=$new_id"
  report_excluded
  exit 0
fi

echo "DIFFERS old=$old_id new=$new_id"
if rd=$(g range-diff "$base..$old" "$trunk..$new" 2>/dev/null) && [ -n "$rd" ]; then
  echo "range-diff:"
  printf '%s\n' "$rd"
else
  echo "differing files:"
  of=$(g diff "${DOPTS[@]}" --name-only "$base" "$old" -- "${specs[@]}") || die "git diff failed (names old)"
  nf=$(g diff "${DOPTS[@]}" --name-only "$trunk" "$new" -- "${specs[@]}") || die "git diff failed (names new)"
  { printf '%s\n' "$of" | sed '/^$/d; s/^/old: /'; printf '%s\n' "$nf" | sed '/^$/d; s/^/new: /'; }
fi
report_excluded
exit 1
