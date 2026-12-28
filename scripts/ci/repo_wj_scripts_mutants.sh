#!/usr/bin/env bash
# repo_wj_scripts_mutants.sh: must-fail check for tests/repo_wj_scripts_resolve_test.rs.
#
# Removes one function from the `fs` FUNCTIONS row of src/stdlib_surface/std_functions_table.rs (what a std PR that
# removes `fs.file_name` or `fs.exists` does to the table) and runs the gate: it has to FAIL. The file is restored on
# every exit. The table holds two `("fs", ...)` rows (functions, then item types), so the anchor is the functions
# row alone: the one line that starts `    ("fs", &["append",`. Exactly one such line, and exactly one `"<name>"`
# in it, or the script stops with "ANCHOR FAILED" (nothing was mutated).
#
# Usage: scripts/ci/repo_wj_scripts_mutants.sh [name ...]   (default: file_name exists)
# Last line: repo_wj_scripts_mutants: mutants=N caught=N
set -u -o pipefail
cd "$(dirname "$0")/../.." || exit 2
TABLE=src/stdlib_surface/std_functions_table.rs
ANCHOR='^    ("fs", &\["append",'
names=("$@")
[ ${#names[@]} -gt 0 ] || names=(file_name exists)
bak=$(mktemp "${TMPDIR:-/tmp}/std_functions_table.XXXXXX") || exit 2
cp "$TABLE" "$bak" || exit 2
trap 'cp "$bak" "$TABLE"; rm -f "$bak"' EXIT

caught=0
for n in "${names[@]}"; do
  rows=$(grep -c -- "$ANCHOR" "$TABLE")
  [ "$rows" = 1 ] || { echo "ANCHOR FAILED: fs function rows found = $rows (want 1)"; exit 2; }
  hits=$(grep -- "$ANCHOR" "$TABLE" | grep -o "\"$n\"" | wc -l | tr -d ' ')
  [ "$hits" = 1 ] || { echo "ANCHOR FAILED: \"$n\" occurs $hits times in the fs function row (want 1)"; exit 2; }
  sed -E "/$ANCHOR/ s/\"$n\", ?//" "$bak" > "$TABLE"
  cmp -s "$TABLE" "$bak" && { echo "ANCHOR FAILED: the mutation of \"$n\" changed nothing"; exit 2; }
  if cargo test --release --test all -- every_repo_wj_program_resolves_against_current_std >"${TMPDIR:-/tmp}/mutant-$n.log" 2>&1; then
    echo "MUTANT SURVIVED: removing fs.$n passed the gate (log: ${TMPDIR:-/tmp}/mutant-$n.log)"
  else
    echo "mutant caught: removing fs.$n fails the gate"
    caught=$((caught + 1))
  fi
  cp "$bak" "$TABLE"
done
echo "repo_wj_scripts_mutants: mutants=${#names[@]} caught=$caught"
[ "$caught" = "${#names[@]}" ]
