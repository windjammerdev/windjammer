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
#         skipped rename detection, empty approved change, shallow repository,
#         info/grafts, git older than 2.42: exit 2. In a partial clone a
#         missing blob is a git error (exit 2), and the message says so.
# Whitespace counts (git patch-id --verbatim needs git 2.40; merge-tree
# --attr-source needs 2.42, so that is the minimum; older git exits 2 instead of
# falling back to the whitespace-blind --stable).
# Excluded paths are not compared; their changed lines and names are listed.
#
# Isolation: only the three commit names are resolved in the caller's
# repository. Every later git call runs in a scratch bare repository that
# borrows the caller's objects through objects/info/alternates, with no
# global, system or repository config, no attribute files, no replace refs, no
# grafts and no caller GIT_* environment. The caller's settings therefore
# cannot change the verdict; the explicit -c pins below stay as a second layer.
set -u

pc_note=
die() { echo "ERROR: $*$pc_note" >&2; exit 2; }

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

ver=$(git --version) || die "cannot run git"
set -- $(printf '%s\n' "$ver" | sed 's/[^0-9.]*\([0-9][0-9]*\)\.\([0-9][0-9]*\).*/\1 \2/')
[ "$#" -eq 2 ] || die "cannot parse git version: $ver"
if [ "$1" -lt 2 ] || { [ "$1" -eq 2 ] && [ "$2" -lt 42 ]; }; then
  die "git 2.42 or newer is required (merge-tree --attr-source; patch-id --verbatim) (found: $ver)"
fi

# --- Caller's repository: locate it and resolve the three names, nothing else.
cg() { GIT_NO_REPLACE_OBJECTS=1 git "$@"; }
caller_gd=$(cg rev-parse --absolute-git-dir) || die "not inside a git repository"
# A partial clone fetches missing blobs lazily from its promisor remote. The
# scratch repository has no remote, so a missing blob is a git error (exit 2);
# every error then names the cause.
if cg config --get-regexp '^(extensions\.partialclone|remote\..*\.promisor)$' >/dev/null 2>&1; then
  pc_note=" (this is a partial clone: patch-id-carry does not fetch missing objects; fetch the blobs of OLD_HEAD, NEW_HEAD, TRUNK and their merge base first, for example with git fetch --refetch)"
fi
objdir=$(cg rev-parse --path-format=absolute --git-path objects) || die "git rev-parse failed (objects)"
fmt=$(cg rev-parse --show-object-format) || die "git rev-parse failed (object format)"
shallow=$(cg rev-parse --is-shallow-repository) || die "git rev-parse failed (shallow)"
# A shallow history hides parents and so moves merge bases; grafts rewrite
# parents. Neither can be trusted for a merge-base decision.
[ "$shallow" = false ] || die "shallow repository: merge bases are unreliable; fetch full history (git fetch --unshallow)"
grafts=$(cg rev-parse --path-format=absolute --git-path info/grafts) || die "git rev-parse failed (grafts)"
if [ -e "$grafts" ]; then die "$grafts exists; grafts rewrite parents and merge bases, remove it"; fi
old=$(cg rev-parse --verify --quiet "${old_in}^{commit}") || die "unknown commit: $old_in"
new=$(cg rev-parse --verify --quiet "${new_in}^{commit}") || die "unknown commit: $new_in"
trunk=$(cg rev-parse --verify --quiet "${trunk_in}^{commit}") || die "unknown trunk: $trunk_in"
# Object directories the caller reaches through the environment (a repository's
# own objects/info/alternates is followed by git from $objdir).
alts=("$objdir")
if [ -n "${GIT_ALTERNATE_OBJECT_DIRECTORIES:-}" ]; then
  IFS=: read -r -a env_alts <<<"$GIT_ALTERNATE_OBJECT_DIRECTORIES"
  for a in "${env_alts[@]}"; do
    [ -n "$a" ] || continue
    case "$a" in \"*) die "quoted GIT_ALTERNATE_OBJECT_DIRECTORIES entries are not supported" ;; /*) ;; *) a=$PWD/$a ;; esac
    alts+=("$a")
  done
fi

# --- Scratch repository: every later git call runs here.
scratch=$(mktemp -d "${TMPDIR:-/tmp}/patch-id-carry.XXXXXX") || die "mktemp failed"
trap 'rm -rf "$scratch"' EXIT
trap 'exit 2' HUP INT TERM
# Drop every caller GIT_* variable (GIT_DIR, GIT_WORK_TREE, GIT_INDEX_FILE,
# GIT_OBJECT_DIRECTORY, GIT_ALTERNATE_OBJECT_DIRECTORIES, GIT_CONFIG_PARAMETERS,
# GIT_CONFIG_COUNT, GIT_GRAFT_FILE, GIT_ATTR_SOURCE, the pathspec switches, ...)
# except the path to git's own programs.
while IFS= read -r v; do
  case "$v" in GIT_EXEC_PATH) ;; GIT_*) unset "$v" ;; esac
done < <(compgen -e)
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 GIT_ATTR_NOSYSTEM=1 GIT_NO_REPLACE_OBJECTS=1 LC_ALL=C
cd "$scratch" || die "cannot enter $scratch"
sg=$scratch/repo.git
git init -q --bare --template= --object-format="$fmt" "$sg" || die "git init failed (scratch repository)"
mkdir -p "$sg/objects/info" && printf '%s\n' "${alts[@]}" > "$sg/objects/info/alternates" || die "cannot write scratch alternates"

g() { git --git-dir="$sg" -c core.attributesFile=/dev/null "$@"; }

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

# --ignore-submodules=none: gitlink changes always count, whatever
# diff.ignoreSubmodules or a .gitmodules ignore= says.
DOPTS=(--no-color --ignore-submodules=none --no-renames --no-textconv --no-ext-diff --diff-algorithm=myers -U3 --inter-hunk-context=0 --no-indent-heuristic --src-prefix=a/ --dst-prefix=b/)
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
# Merge attributes would let a conflict merge "cleanly": tracked .gitattributes
# are ignored (empty attr source), and the scratch repository has no
# info/attributes, user-level or system attribute file.
empty_tree=$(g hash-object -t tree /dev/null) || die "git hash-object failed"
# Merge settings that change the merged tree, pinned to git's defaults (the
# scratch repository has no config, so these are the second layer):
# renormalize (with autocrlf) rewrites line endings, renames=false turns a
# rename/delete into a clean merge, directoryRenames moves new files, and a low
# renameLimit disables rename detection.
MERGE_PINS=(-c merge.renormalize=false -c merge.renames=true -c merge.directoryRenames=conflict -c merge.renameLimit=7000)
# Past the rename limit, merge-ort skips inexact rename detection and only
# warns (on stderr, with --messages), so a rename/delete conflict can merge
# "cleanly". That exits 2: no limit removes the cutoff (<=0 means 32767), so a
# skipped detection is refused instead of trusted.
mt() { GIT_ATTR_NOSYSTEM=1 g "${MERGE_PINS[@]}" --attr-source="$empty_tree" merge-tree --write-tree --messages "$@" 2>"$scratch/mt.err"; }
# Criss-cross history has several merge bases. The virtual base (no
# --merge-base) and each single base can merge differently, and the approved
# diff shows only one of them, so every merge must give the same tree.
mt_tree=
for b in "" $bases; do
  if [ -z "$b" ]; then mt_out=$(mt "$trunk" "$old"); else mt_out=$(mt --merge-base="$b" "$trunk" "$old"); fi
  mt_rc=$?
  if [ "$mt_rc" -eq 1 ]; then die "approved change does not merge cleanly onto $trunk_in"; fi
  [ "$mt_rc" -eq 0 ] || { cat "$scratch/mt.err" >&2; die "git merge-tree failed (rc=$mt_rc)"; }
  if grep -q 'rename detection was skipped' "$scratch/mt.err"; then
    die "rename detection was skipped (more rename candidates than merge.renameLimit=7000); review by hand"
  fi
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
