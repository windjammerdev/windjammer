#!/bin/sh
# Self-test for the mutation scripts' restore step (scripts/verify-*mutations.sh). Every line that moves a `.mutbak`
# backup back over its source must also `touch` it: `mv` keeps the backup's mtime, which is older than the mutant
# cargo just built, so cargo sees nothing new and every later build in that target dir (the script's next mutant, or a
# plain `cargo test --lib` after it) still links the mutant. A T4 run did exactly that: resident_no_leak failed at
# launch 11, the first launch that must evict, because resnoevict was still compiled into wj-lane-kernel.
#
# Mutant `restorenotouch` (a restore line without the touch) turns this red: drop `; touch "$file"` from any restore
# in scripts/verify-gpu-launch-mutations.sh and run `sh scripts/lib/mutation-restore-selftest.sh`.
D=$(cd "$(dirname "$0")/.." && pwd)
T=$(mktemp -d "${TMPDIR:-/tmp}/mutrestore-selftest.XXXXXX") || exit 2
trap 'rm -rf "$T"' EXIT INT TERM
fails=0
# scan FILE...: print each restore line (a `mv` of a `.mutbak`) that does not touch the restored file; exit 1 if any
scan() {
    awk '/(^|[^a-z_])mv / && /\.mutbak/ && !/touch / { print FILENAME ":" FNR ": " $0; bad = 1 } END { exit bad }' "$@"
}
plant() { # NAME WANT(0|1) -- the planted body is on stdin
    cat > "$T/p.sh"
    scan "$T/p.sh" >"$T/out" 2>&1; got=$?
    if [ "$got" = "$2" ]; then echo "ok    $1"; else echo "FAIL  $1: scan exit $got, want $2"; fails=$((fails + 1)); fi
}
plant "restore without touch is refused" 1 <<'X'
    mv "$file.mutbak" "$file"
X
plant "trap restore without touch is refused" 1 <<'X'
trap 'for f in src/*.mutbak; do [ -e "$f" ] && mv "$f" "${f%.mutbak}"; done' EXIT
X
plant "restore with touch passes" 0 <<'X'
    mv "$file.mutbak" "$file"; touch "$file"
X
plant "trap restore with touch passes" 0 <<'X'
trap 'for f in src/*.mutbak; do [ -e "$f" ] && mv "$f" "${f%.mutbak}" && touch "${f%.mutbak}"; done' EXIT
X
plant "the backup copy is not a restore" 0 <<'X'
    cp "$file" "$file.mutbak" || exit 2
X
set -- "$D"/verify-*mutations.sh
if [ ! -e "$1" ]; then
    echo "FAIL  no scripts/verify-*mutations.sh found under $D"; fails=$((fails + 1))
elif scan "$@"; then
    echo "ok    every restore in $# mutation scripts touches the restored file"
else
    echo "FAIL  the restores above keep the backup's mtime (cargo would keep the mutant)"; fails=$((fails + 1))
fi
[ "$fails" -eq 0 ] || { echo "mutation-restore selftest: $fails failed"; exit 1; }
echo "mutation-restore selftest: passed"
