#!/bin/sh
# Mutation checks for the database files a SQL statement opens (crates/windjammer-runtime/src/caps_core/scope_match.rs
# `sqlite_statement_use`, shared by the interpreter and the compiled runtime): each mutation below removes one rule,
# and the named tests must then fail. Run from the repository root (through the build slot on shared machines). Prints
# one line per mutation and exits non-zero if any mutation survives or does not apply.
set -u
SCRIPT_DIR=$(cd "$(dirname "$0")" && pwd)
. "$SCRIPT_DIR/lib/test-count.sh"
TMPF=$(mktemp "${TMPDIR:-/tmp}/db-attach-mut.XXXXXX") || exit 2
F=crates/windjammer-runtime/src/caps_core/scope_match.rs
survivors=0
notrun=0
# mutate PERL-SUBSTITUTION TEST-FILTER : apply, run the tests the filter names, restore. A kill is a test that ran and
# failed; a mutant that does not compile is not one.
mutate() {
    expr=$1; name=$2
    cp "$F" "$F.mutbak" || exit 2
    perl -0pi -e "$expr" "$F"
    if cmp -s "$F" "$F.mutbak"; then
        echo "NOT APPLIED  $expr"
        mv "$F.mutbak" "$F"; touch "$F"; survivors=$((survivors + 1)); return
    fi
    if cargo test -q --release --test all -- "$name" >"$TMPF" 2>&1; then
        if [ "$(tc_sum "$TMPF")" -eq 0 ]; then
            echo "NOT RUN (0 tests)  $expr  ($name)"; notrun=$((notrun + 1))
        else
            echo "SURVIVED     $expr  ($name)"; survivors=$((survivors + 1))
        fi
    elif grep -q 'test result: FAILED' "$TMPF"; then
        echo "killed       $expr  ($name)"
    else
        echo "NOT RUN (build or harness error)  $expr  ($name)"; tail -20 "$TMPF"; notrun=$((notrun + 1))
    fi
    # a restored file must be newer than the mutant's build, or cargo keeps the mutant
    mv "$F.mutbak" "$F"; touch "$F"
}
trap 'rm -f "$TMPF"; [ -e "$F.mutbak" ] && mv "$F.mutbak" "$F" && touch "$F"' EXIT INT TERM
# an attached database opens unchecked: ATTACH (and VACUUM INTO, which attaches its target) no longer asks the gate
mutate 's/\(ATTACH, Some\(name\)\) => SqlFileUse::Write\(name\),/(ATTACH, Some(_name)) => SqlFileUse::Free,/' std_db_attach_capability_test
echo "survivors: $survivors  not run: $notrun"
[ "$survivors" -eq 0 ] || exit 1
[ "$notrun" -eq 0 ] || exit 3
