#!/usr/bin/env bash
# Selftest for clippy-ratchet.sh --where, no cargo: feeds a saved clippy JSON fixture through --from. Run from the repo root:
#   bash scripts/ci/selftest/clippy-ratchet-where-selftest.sh
# The bare lint name (as clippy's help spells it) and the clippy::-prefixed name must list the same sites; an unknown name must exit nonzero.
cd "$(dirname "$0")/../../.."
fx=$(mktemp "${TMPDIR:-/tmp}/clippy-where-fx.XXXXXX"); trap 'rm -f "$fx"' EXIT
msg() { printf '{"reason":"compiler-message","message":{"level":"error","code":{"code":"%s"},"spans":[{"is_primary":true,"file_name":"%s","line_start":%s,"column_start":%s}]}}\n' "$1" "$2" "$3" "$4"; }
{ msg clippy::items_after_test_module src/a.rs 10 1; msg clippy::items_after_test_module src/b.rs 20 5; msg clippy::vec_box src/c.rs 3 3; } >"$fx"
run() { bash scripts/ci/clippy-ratchet.sh --from "$fx" --os linux --where "$1" 2>/dev/null; }
fail=0
sites() { sed -n '/ at:$/,$p' | grep '^  src/'; }
pre=$(run clippy::items_after_test_module | sites)
bare=$(run items_after_test_module | sites)
if [ -n "$pre" ] && [ "$pre" = "$bare" ] && [ "$(echo "$bare" | wc -l | tr -d ' ')" = 2 ]; then
  echo "PASS --where bare name and clippy:: name print the same 2 sites"
else echo "FAIL --where bare name: got '$bare', clippy:: form gave '$pre'"; fail=1; fi
run no_such_lint_xyz >/dev/null; rc=$?
if [ $rc = 2 ]; then echo "PASS --where unknown lint exits nonzero (rc $rc)"; else echo "FAIL --where unknown lint exited 0"; fail=1; fi
[ $fail = 0 ] && echo "clippy-ratchet-where selftest: all passed" || echo "clippy-ratchet-where selftest: FAILED"
exit $fail
