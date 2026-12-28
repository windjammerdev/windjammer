#!/usr/bin/env bash
# repo_wj_scripts_mutants.sh: must-fail check for tests/repo_wj_scripts_resolve_test.rs.
# PRIVATE CLONE ONLY: it rewrites src/stdlib_surface/std_functions_table.rs in place for two release test builds,
# so no other build may share the checkout. A dirty tree is refused.
#
# Removes one function from the `fs` FUNCTIONS row of the std table (what a std PR that removes `fs.file_name` or
# `fs.exists` does to it) and runs the gate: it has to FAIL with WJ0002 naming the removed function. The file is
# restored on every exit. The table holds two `("fs", ...)` rows (functions, then item types), so the anchor is the
# functions row alone: the one line that starts `    ("fs", &["append",`. Exactly one such line, and exactly one
# `"<name>"` in it, or the script stops with "ANCHOR FAILED" (nothing was mutated).
#
# The callers of fs.file_name and fs.exists are under scripts/wj, which needs the ecosystem. The script finds it by
# the repository's rule (WJ_ECOSYSTEM, which must hold packages/; else ./windjammer-ecosystem) or exits 2 with
# "ECOSYSTEM MISSING". A baseline run on the unmutated table must be green or it exits 2 with "BASELINE RED".
#
# Usage: scripts/ci/repo_wj_scripts_mutants.sh [name ...]   (default: file_name exists)
# Last line: repo_wj_scripts_mutants: mutants=N caught=N
set -u -o pipefail
cd "$(dirname "$0")/../.." || exit 2
TABLE=src/stdlib_surface/std_functions_table.rs
ANCHOR='^    ("fs", &\["append",'
TEST=every_repo_wj_program_resolves_against_current_std
LOGDIR="${TMPDIR:-/tmp}"

if [ -n "${WJ_ECOSYSTEM:-}" ]; then
  eco="$WJ_ECOSYSTEM"
else
  eco="$PWD/windjammer-ecosystem"
fi
[ -d "$eco/packages" ] || { echo "ECOSYSTEM MISSING: no packages/ in $eco (set WJ_ECOSYSTEM to a checkout of windjammer-ecosystem)"; exit 2; }
export WJ_ECOSYSTEM="$eco"

[ -z "$(git status --porcelain --untracked-files=no)" ] || { echo "DIRTY TREE: commit or stash first (this script rewrites $TABLE; private clone only)"; exit 2; }

names=("$@")
[ ${#names[@]} -gt 0 ] || names=(file_name exists)
bak=$(mktemp "${TMPDIR:-/tmp}/std_functions_table.XXXXXX") || exit 2
cp "$TABLE" "$bak" || exit 2
trap 'cp "$bak" "$TABLE"; rm -f "$bak"' EXIT

run_gate() { cargo test --release --test all -- "$TEST" --nocapture >"$1" 2>&1; }

if ! run_gate "$LOGDIR/mutant-baseline.log"; then
  echo "BASELINE RED: the gate fails on the unmutated table (log: $LOGDIR/mutant-baseline.log)"
  exit 2
fi

caught=0
for n in "${names[@]}"; do
  rows=$(grep -c -- "$ANCHOR" "$TABLE")
  [ "$rows" = 1 ] || { echo "ANCHOR FAILED: fs function rows found = $rows (want 1)"; exit 2; }
  hits=$(grep -- "$ANCHOR" "$TABLE" | grep -o "\"$n\"" | wc -l | tr -d ' ')
  [ "$hits" = 1 ] || { echo "ANCHOR FAILED: \"$n\" occurs $hits times in the fs function row (want 1)"; exit 2; }
  sed -E "/$ANCHOR/ s/\"$n\", ?//" "$bak" > "$TABLE"
  cmp -s "$TABLE" "$bak" && { echo "ANCHOR FAILED: the mutation of \"$n\" changed nothing"; exit 2; }
  log="$LOGDIR/mutant-$n.log"
  if run_gate "$log"; then
    echo "MUTANT SURVIVED: removing fs.$n passed the gate (log: $log)"
  elif grep -q "WJ0002.*$n" "$log"; then
    echo "mutant caught: removing fs.$n fails the gate with WJ0002 naming it"
    caught=$((caught + 1))
  else
    echo "MUTANT FAILED FOR ANOTHER REASON: removing fs.$n failed the gate without WJ0002 naming it (log: $log)"
  fi
  cp "$bak" "$TABLE"
done
echo "repo_wj_scripts_mutants: mutants=${#names[@]} caught=$caught"
[ "$caught" = "${#names[@]}" ]
