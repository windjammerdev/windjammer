#!/usr/bin/env bash
# Selftest for patch-id-carry.sh. Builds a throwaway repo and checks four cases.
# PIC_SCRIPT=<path> overrides the script under test (used for the must-fail run).
set -u
here=$(cd "$(dirname "$0")" && pwd)
script=${PIC_SCRIPT:-$here/patch-id-carry.sh}
tmp=$(mktemp -d "${TMPDIR:-/tmp}/pic-selftest.XXXXXX") || exit 2
trap 'rm -rf "$tmp"' EXIT
export HOME="$tmp/home"; mkdir -p "$HOME"
export GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null
export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@example.invalid GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@example.invalid

fails=0
check() { # name, ok(0/1), detail
  if [ "$2" -eq 0 ]; then echo "PASS $1"; else echo "FAIL $1: $3"; fails=$((fails+1)); fi
}

r="$tmp/repo"; git init -q "$r" && cd "$r" || exit 2
git checkout -q -b trunk
seq 1 20 > f.txt; echo a > g.txt; mkdir .config; echo k=1 > .config/c.toml
git add -A && git commit -qm base
git checkout -q -b feat
sed 's/^10$/ten/' f.txt > f.tmp && mv f.tmp f.txt
git commit -qam feature
old=$(git rev-parse HEAD)
git checkout -q trunk
echo b >> g.txt; git commit -qam "unrelated trunk change"
git checkout -q feat
git merge -q --no-edit trunk
new_a=$(git rev-parse HEAD)

run() { out=$("$script" "$@" 2>&1); rc=$?; }
script=$(cd "$(dirname "$script")" && pwd)/$(basename "$script")

# (a) merge with unrelated trunk change carries
run "$old" "$new_a" trunk
case "$out" in CARRY\ patch-id=*) ok=0 ;; *) ok=1 ;; esac
check "a: unrelated trunk merge carries" $(( ok + rc )) "rc=$rc out=$out"

# (b) one extra changed line differs
echo extra >> f.txt; git commit -qam "extra line"
new_b=$(git rev-parse HEAD)
run "$old" "$new_b" trunk
case "$out" in DIFFERS\ old=*) ok=0 ;; *) ok=1 ;; esac
[ "$rc" -eq 1 ] || ok=1
check "b: extra line differs, exit 1" $ok "rc=$rc out=$out"

# (c) unknown sha exits 2
run 0123456789012345678901234567890123456789 "$new_a" trunk
check "c: unknown sha exits 2" $(( rc == 2 ? 0 : 1 )) "rc=$rc out=$out"

# (d) change only under excluded path carries and lists it
git checkout -q -b feat-d "$new_a"
echo k=2 > .config/c.toml; git commit -qam "config only"
new_d=$(git rev-parse HEAD)
run "$old" "$new_d" trunk
ok=1
case "$out" in CARRY\ patch-id=*) case "$out" in *"old:"*|*"new:"*) case "$out" in *k=2*) ok=0 ;; esac ;; esac ;; esac
[ "$rc" -eq 0 ] || ok=1
check "d: excluded-path-only change carries, listed" $ok "rc=$rc out=$out"

if [ "$fails" -ne 0 ]; then echo "selftest: $fails failure(s)"; exit 1; fi
echo "selftest: all passed"
