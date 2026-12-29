#!/usr/bin/env bash
# Selftest for patch-id-carry.sh. Builds a throwaway repo and checks the cases,
# then (unless PIC_NO_MUTANTS is set) plants mutants of the script and requires
# the selftest to fail for each one.
# PIC_SCRIPT=<path> overrides the script under test.
set -u
here=$(cd "$(dirname "$0")" && pwd)
script=${PIC_SCRIPT:-$here/patch-id-carry.sh}
script=$(cd "$(dirname "$script")" && pwd)/$(basename "$script")
real_git=$(command -v git) || exit 2
tmp=$(mktemp -d "${TMPDIR:-/tmp}/pic-selftest.XXXXXX") || exit 2
trap 'rm -rf "$tmp"' EXIT
export HOME="$tmp/home"; mkdir -p "$HOME"
export GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null
export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@example.invalid GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@example.invalid
unset GIT_NO_REPLACE_OBJECTS

# git shim: PIC_SHIM=patchid makes patch-id fail; PIC_SHIM=oldver reports git 2.39.
mkdir "$tmp/shim"
cat > "$tmp/shim/git" <<SHIM
#!/bin/sh
case "\${PIC_SHIM:-}:\$1" in
  patchid:patch-id) exit 1 ;;
  patchempty:patch-id) cat >/dev/null; exit 0 ;;
  oldver:--version) echo "git version 2.39.0"; exit 0 ;;
esac
exec "$real_git" "\$@"
SHIM
chmod +x "$tmp/shim/git"

fails=0
check() { # name, status(0 ok), detail
  if [ "$2" -eq 0 ]; then echo "PASS $1"; else echo "FAIL $1: $3"; fails=$((fails+1)); fi
}
run() { out=$("$script" "$@" 2>&1); rc=$?; }
runin() { d=$1; shift; out=$(cd "$d" && "$script" "$@" 2>&1); rc=$?; }
want() { # name, expected rc, output glob
  local ok=0
  [ "$rc" -eq "$2" ] || ok=1
  case "$out" in $3) ;; *) ok=1 ;; esac
  check "$1" $ok "rc=$rc out=$out"
}

r="$tmp/repo"; git init -q "$r" && cd "$r" || exit 2
git checkout -q -b trunk
seq 1 20 > f.txt; echo a > g.txt; mkdir .config src
echo k=1 > .config/c.toml
printf 'fn main() {\n}\n' > src/m.wj
git add -A && git commit -qm base
base=$(git rev-parse HEAD)
git checkout -q -b feat
sed 's/^10$/ten/' f.txt > f.tmp && mv f.tmp f.txt
printf 'fn main() {\n    let s = "a b";\n}\n' > src/m.wj
git commit -qam feature
old=$(git rev-parse HEAD)
git checkout -q trunk
{ echo zero; cat f.txt; } > f.tmp && mv f.tmp f.txt   # shifts hunk line numbers
echo b >> g.txt; git commit -qam "unrelated trunk change"
git checkout -q feat
git merge -q --no-edit trunk
new_a=$(git rev-parse HEAD)

# (a) merge with unrelated trunk change (shifting line numbers) carries
run "$old" "$new_a" trunk
want "a: unrelated trunk merge carries" 0 "CARRY patch-id=*"

# (b) one extra changed line differs
echo extra >> f.txt; git commit -qam "extra line"
new_b=$(git rev-parse HEAD)
run "$old" "$new_b" trunk
want "b: extra line differs, exit 1" 1 "DIFFERS old=*"

# (c) unknown sha exits 2
run 0123456789012345678901234567890123456789 "$new_a" trunk
want "c: unknown sha exits 2" 2 "ERROR*"

# (d) change only under excluded path carries, path listed; binary listed by name
git checkout -q -b feat-d "$new_a"
echo k=2 > .config/c.toml
printf '\000\001\002bin' > .config/blob.bin
git add -A; git commit -qm "config only"
new_d=$(git rev-parse HEAD)
run "$old" "$new_d" trunk
ok=1
case "$out" in CARRY\ patch-id=*) case "$out" in *k=2*) case "$out" in *.config/blob.bin*) ok=0 ;; esac ;; esac ;; esac
[ "$rc" -eq 0 ] || ok=1
check "d: excluded-path change carries, lines and binary name listed" $ok "rc=$rc out=$out"

# (e) whitespace-only change inside a string literal differs
git checkout -q -b feat-e "$new_a"
sed 's/"a b"/"ab"/' src/m.wj > m.tmp && mv m.tmp src/m.wj
git commit -qam "ws change"
run "$old" "$(git rev-parse HEAD)" trunk
want "e: whitespace-only change differs" 1 "DIFFERS old=*"
git checkout -q -b feat-e2 "$new_a"
sed 's/^    let/let/' src/m.wj > m.tmp && mv m.tmp src/m.wj
git commit -qam "indent change"
run "$old" "$(git rev-parse HEAD)" trunk
want "e2: indentation-only change differs" 1 "DIFFERS old=*"

# (f) run from a subdirectory still compares the whole tree
git checkout -q -b feat-f "$new_a"
echo evil >> g.txt; git commit -qam "top-level change"
new_f=$(git rev-parse HEAD)
runin "$r/src" "$old" "$new_f" trunk
want "f: subdirectory run still sees top-level change" 1 "DIFFERS old=*"
runin "$r/src" "$old" "$new_a" trunk
want "f2: subdirectory run carries a clean merge" 0 "CARRY patch-id=*"

# (g) approved head with no change outside excluded paths exits 2
git checkout -q -b cfgonly trunk
echo k=2 > .config/c.toml; git commit -qam "cfg only"
cfg_old=$(git rev-parse HEAD)
echo 'k=999; danger=1' > .config/c.toml; git commit -qam "cfg more"
run "$cfg_old" "$(git rev-parse HEAD)" trunk
want "g: empty approved change exits 2" 2 "ERROR*nothing to carry*"

# (h) NEW not containing TRUNK exits 2 with a clear message
run "$old" "$old" trunk
want "h: new head without trunk exits 2" 2 "ERROR*does not contain TRUNK*"

# (i) a failing git diff (missing blob) exits 2, not an empty diff
git checkout -q -b feat-i "$new_a"
echo "unique-$$" > uniq.txt; git add uniq.txt; git commit -qm "uniq"
blob=$(git rev-parse HEAD:uniq.txt)
chmod -R u+w .git/objects; rm -f ".git/objects/$(echo "$blob" | cut -c1-2)/$(echo "$blob" | cut -c3-)"
run "$old" "$(git rev-parse HEAD)" trunk
want "i: git diff failure exits 2" 2 "*ERROR: git diff failed*"

# (j) a failing patch-id exits 2
out=$(PIC_SHIM=patchid PATH="$tmp/shim:$PATH" "$script" "$old" "$new_a" trunk 2>&1); rc=$?
want "j: patch-id failure exits 2" 2 "ERROR*patch-id failed*"

# (k) git older than 2.40 exits 2, no fallback
out=$(PIC_SHIM=oldver PATH="$tmp/shim:$PATH" "$script" "$old" "$new_a" trunk 2>&1); rc=$?
want "k: git older than 2.40 exits 2" 2 "ERROR*2.40*"

# (l) a replace ref on the dirty head must not hide its real content
git replace "$new_b" "$new_a"
run "$old" "$new_b" trunk
git replace -d "$new_b" >/dev/null
want "l: replace ref ignored, real head compared" 1 "DIFFERS old=*"

# (m) a hunk moved to another function with identical context differs
out=$(PIC_SHIM=patchempty PATH="$tmp/shim:$PATH" "$script" "$old" "$new_a" trunk 2>&1); rc=$?
want "m0: patch-id printing nothing exits 2" 2 "*ERROR*patch-id failed*"
gen() { # extra line placed in function $1 (a, b or none)
  local f
  for f in a b; do
    printf 'fn %s() {\n    let r = load();\n    let s = r;\n    work(r);\n' "$f"
    [ "$1" = "$f" ] && printf '    check(r);\n'
    printf '    return r;\n}\n\n'
  done
}
r2="$tmp/repo2"; git init -q "$r2" && cd "$r2" || exit 2
git checkout -q -b trunk
gen none > c.wj; echo a > g.txt; git add -A; git commit -qm base
git checkout -q -b feat; gen a > c.wj; git commit -qam "insert in a"; m_old=$(git rev-parse HEAD)
git checkout -q trunk; echo b >> g.txt; git commit -qam "unrelated"
git checkout -q feat; git merge -q --no-edit trunk; m_ok=$(git rev-parse HEAD)
run "$m_old" "$m_ok" trunk
want "m1: clean merge carries" 0 "CARRY patch-id=*"
gen b > c.wj; git commit -qam "move to b"
run "$m_old" "$(git rev-parse HEAD)" trunk
want "m: moved hunk with identical context differs" 1 "DIFFERS old=*"

# (n) NEW equal to TRUNK (whole change dropped) differs
git checkout -q -b dropped trunk; git commit -q --allow-empty -m "same tree as trunk"
run "$m_old" "$(git rev-parse HEAD)" trunk
want "n: new head equal to trunk differs, exit 1" 1 "DIFFERS old=* new=empty*"

# (o) a conflicting merge of the approved change exits 2
r3="$tmp/repo3"; git init -q "$r3" && cd "$r3" || exit 2
git checkout -q -b trunk; echo one > h.txt; git add -A; git commit -qm base
git checkout -q -b feat; echo pr > h.txt; git commit -qam pr; c_old=$(git rev-parse HEAD)
git checkout -q trunk; echo other > h.txt; git commit -qam "trunk edits same line"
git checkout -q feat; git merge -q -X ours --no-edit trunk >/dev/null 2>&1
run "$c_old" "$(git rev-parse HEAD)" trunk
want "o: conflicting approved change exits 2" 2 "*ERROR*merge cleanly*"

if [ "$fails" -ne 0 ]; then echo "selftest: $fails failure(s)"; exit 1; fi
echo "selftest: all cases passed"

# Must-fail runner: each mutant of the script has to make this selftest fail.
[ -n "${PIC_NO_MUTANTS:-}" ] && exit 0
cd "$tmp" || exit 2
mfails=0
mutant() { # name, sed expression
  local m="$tmp/mutant-$1.sh" mrc
  sed "$2" "$script" > "$m"
  if cmp -s "$m" "$script"; then echo "MUTANT $1: pattern did not apply"; mfails=$((mfails+1)); return; fi
  chmod +x "$m"
  PIC_SCRIPT="$m" PIC_NO_MUTANTS=1 bash "$here/patch-id-carry-selftest.sh" >"$tmp/mutant-$1.log" 2>&1
  mrc=$?
  if [ "$mrc" -ne 0 ]; then echo "MUTANT $1: killed (selftest rc=$mrc)"; else echo "MUTANT $1: SURVIVED"; mfails=$((mfails+1)); fi
}
mutant always-carry        's/^if \[ "\$same_rc" -eq 0 \]; then/if true; then/'
mutant swallow-diff-error  's/|| die "git diff failed (new)"/|| true/'
mutant pid-zeros-on-fail   's/|| die "patch-id failed (old)"/|| old_id=000000000000/; s/|| die "patch-id failed (new)"/|| new_id=000000000000/'
mutant no-replace-export   's/^export GIT_NO_REPLACE_OBJECTS=1$/:/'
mutant no-version-check    's/-lt 40/-lt 0/'
mutant cwd-relative-specs  's/^cd "\$top" .*$/:/; s/^specs=(.*$/specs=(.)/'
mutant allow-empty-old     's/^if \[ -z "\$old_diff" \]; then/if false; then/'
mutant skip-ancestor-check 's/^if \[ "\$rc" -eq 1 \]; then die "NEW_HEAD.*$/:/'
mutant patch-id-decides    's/^if \[ "\$same_rc" -eq 0 \]; then/if [ "$old_id" = "$new_id" ]; then/'
mutant new-id-from-old     's/new_id=empty;/new_id=$old_id;/'
mutant no-empty-id-guard   's/^  \[ -n "\$out" \] || { echo "patch-id printed nothing.*$/  :/'
mutant no-exclude          's/specs+=(":(top,exclude)\$e")/:/'
if [ "$mfails" -ne 0 ]; then echo "must-fail: $mfails mutant(s) not killed"; exit 1; fi
echo "must-fail: all mutants killed"
