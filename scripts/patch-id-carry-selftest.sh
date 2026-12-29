#!/usr/bin/env bash
# Selftest for patch-id-carry.sh. Builds throwaway repos and checks the cases.
#   bash scripts/patch-id-carry-selftest.sh                 cases only (fast)
#   PIC_MUTANTS=1 bash scripts/patch-id-carry-selftest.sh   cases, then every
#       mutant of the script, which must each make the cases fail. Mutants run
#       in parallel, PIC_JOBS at a time (default 4).
# PIC_SCRIPT=<path> overrides the script under test.
set -u
here=$(cd "$(dirname "$0")" && pwd)
self=$here/$(basename "$0")
script=${PIC_SCRIPT:-$here/patch-id-carry.sh}
script=$(cd "$(dirname "$script")" && pwd)/$(basename "$script")
real_git=$(command -v git) || exit 2
tmp=$(mktemp -d "${TMPDIR:-/tmp}/pic-selftest.XXXXXX") || exit 2
trap 'rm -rf "$tmp"' EXIT
export HOME="$tmp/home"; mkdir -p "$HOME"
export GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null
export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@example.invalid GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@example.invalid
unset GIT_NO_REPLACE_OBJECTS
# The script's scratch repositories go here, so the cleanup can be checked.
mkdir "$tmp/scratch"; export TMPDIR="$tmp/scratch"

# git shim: PIC_SHIM=patchid makes patch-id fail; PIC_SHIM=oldver reports git 2.39.
# PIC_SHIM=sysattr stands in for a system gitattributes file at \$PIC_SYSATTR
# (the real one sits at a fixed path such as /etc/gitattributes): unless
# GIT_ATTR_NOSYSTEM=1, that file is read even when core.attributesFile is set.
# PIC_SHIM=sysconfig stands in for the default system config file at
# \$PIC_SYSCONFIG (such as /etc/gitconfig): git reads it unless
# GIT_CONFIG_NOSYSTEM=1, also when GIT_CONFIG_SYSTEM is unset.
mkdir "$tmp/shim"
cat > "$tmp/shim/git" <<SHIM
#!/bin/sh
if [ "\${PIC_SHIM:-}" = sysconfig ] && [ "\${GIT_CONFIG_NOSYSTEM:-}" != 1 ]; then
  GIT_CONFIG_SYSTEM=\$PIC_SYSCONFIG; export GIT_CONFIG_SYSTEM
fi
if [ "\${PIC_SHIM:-}" = sysattr ] && [ "\${GIT_ATTR_NOSYSTEM:-}" != 1 ]; then
  seen=
  for a; do
    shift
    case "\$a" in core.attributesFile=/dev/null) a="core.attributesFile=\$PIC_SYSATTR"; seen=1 ;; esac
    set -- "\$@" "\$a"
  done
  [ -n "\$seen" ] || set -- -c "core.attributesFile=\$PIC_SYSATTR" "\$@"
fi
sub= skip=
for a; do
  if [ -n "\$skip" ]; then skip=; continue; fi
  case "\$a" in -c|-C) skip=1 ;; -*) ;; *) sub=\$a; break ;; esac
done
case "\${PIC_SHIM:-}:\${sub:-\$1}" in
  patchid:patch-id) exit 1 ;;
  patchempty:patch-id) cat >/dev/null; exit 0 ;;
  oldver:--version) echo "git version 2.39.0"; exit 0 ;;
  oldver41:--version) echo "git version 2.41.0"; exit 0 ;;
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

# (k) git older than 2.42 exits 2, no fallback
out=$(PIC_SHIM=oldver PATH="$tmp/shim:$PATH" "$script" "$old" "$new_a" trunk 2>&1); rc=$?
want "k: git older than 2.42 exits 2" 2 "ERROR*2.42*"
out=$(PIC_SHIM=oldver41 PATH="$tmp/shim:$PATH" "$script" "$old" "$new_a" trunk 2>&1); rc=$?
want "k2: git 2.41 exits 2 (--attr-source needs 2.42)" 2 "ERROR*2.42*"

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

# (p) criss-cross history: several merge bases
tick=0
tk() { tick=$((tick+1)); d=$(printf "2020-01-01T00:00:%02d+0000" "$tick"); export GIT_AUTHOR_DATE=$d GIT_COMMITTER_DATE=$d; }  # fixed order, no same-second ties
r4="$tmp/repo4"; git init -q "$r4" && cd "$r4" || exit 2
git checkout -q -b trunk; echo L=a > f.txt; git add -A; tk; git commit -qm root
git branch feat
echo L=b > f.txt; tk; git commit -qam B1
git checkout -q feat; echo feat > feat.txt; git add -A; tk; git commit -qm B2
git checkout -q trunk; tk; git merge -q --no-edit feat >/dev/null 2>&1
git checkout -q feat; tk; git merge -q --no-edit trunk~1 >/dev/null 2>&1
tk; echo pr > pr.txt; git add -A; tk; git commit -qm pr; x_old=$(git rev-parse HEAD)
tk; git checkout -q trunk; echo L=a > f.txt; tk; git commit -qam "trunk reverts L"
tk; git checkout -q feat; tk; git merge -q --no-edit trunk >/dev/null 2>&1; x_ok=$(git rev-parse HEAD)
tk; echo L=b > f.txt; tk; git commit -qam "undo trunk revert"; x_bad=$(git rev-parse HEAD)
nb=$(git merge-base --all "$x_old" trunk | wc -l | tr -d ' ')
check "p0: fixture has several merge bases" $(( nb > 1 ? 0 : 1 )) "bases=$nb"
sb=$(git merge-base "$x_old" trunk); b2=$(git rev-parse :/B2)
check "p0b: merge-base picks the feat-side base" $([ "$sb" = "$b2" ] && echo 0 || echo 1) "picked=$sb b2=$b2"
unset GIT_AUTHOR_DATE GIT_COMMITTER_DATE
# The virtual base and the single bases merge differently here, so neither
# can be trusted alone: both heads exit 2 for a review by hand.
run "$x_old" "$x_ok" trunk
want "p1: criss-cross with disagreeing merge bases exits 2" 2 "*ERROR*merge bases disagree*"
run "$x_old" "$x_bad" trunk
want "p: criss-cross head undoing a trunk change exits 2" 2 "*ERROR*merge bases disagree*"

# (p2) criss-cross merge on the PR branch silently drops a trunk change: the
# approved diff (from the single merge base) never shows it, so a head that
# reverts it on trunk must not carry
r7="$tmp/repo7"; git init -q "$r7" && cd "$r7" || exit 2
printf 'l1\nl2\nl3\nl4\nl5\nl6\nl7\nl8\nl9\n' > f; git checkout -q -b trunk; git add f; tk; git commit -qm W
git branch side
git checkout -q side; sed 's/^l8$/B/' f > f.tmp && mv f.tmp f; tk; git commit -qam b; y_b=$(git rev-parse HEAD)
git checkout -q trunk; sed 's/^l2$/A/' f > f.tmp && mv f.tmp f; tk; git commit -qam a; y_a=$(git rev-parse HEAD)
tk; git merge -q --no-edit side >/dev/null 2>&1
git checkout -q -b feat "$y_b"; tk; git merge -q --no-edit "$y_a" >/dev/null 2>&1
sed 's/^B$/l8/' f > f.tmp && mv f.tmp f; tk; git commit -q --amend -am "merge, drops b"
echo pr > pr.txt; git add pr.txt; tk; git commit -qm pr; y_old=$(git rev-parse HEAD)
git checkout -q -b new trunk; tk; git merge -q --no-edit "$y_old" >/dev/null 2>&1; y_new=$(git rev-parse HEAD)
nb=$(git merge-base --all "$y_old" trunk | wc -l | tr -d ' ')
check "p2-0: fixture has several merge bases" $(( nb > 1 ? 0 : 1 )) "bases=$nb"
unset GIT_AUTHOR_DATE GIT_COMMITTER_DATE
run "$y_old" "$y_new" trunk
want "p2: criss-cross merge dropping a trunk change exits 2" 2 "*ERROR*merge bases disagree*"

# (q) a local info/attributes merge=union is ignored: the conflict still exits 2
r5="$tmp/repo5"; git init -q "$r5" && cd "$r5" || exit 2
git checkout -q -b trunk; echo one > h.txt; git add -A; git commit -qm base
git checkout -q -b feat; echo pr > h.txt; git commit -qam pr; q_old=$(git rev-parse HEAD)
git checkout -q trunk; echo other > h.txt; git commit -qam "trunk edits same line"
git checkout -q feat; git merge -q -X ours --no-edit trunk >/dev/null 2>&1
mkdir -p .git/info; echo 'h.txt merge=union' > .git/info/attributes
run "$q_old" "$(git rev-parse HEAD)" trunk
rm -f .git/info/attributes
want "q: info/attributes merge=union ignored, conflict exits 2" 2 "*ERROR*merge cleanly*"

# (q2) a tracked .gitattributes merge=union is ignored: the conflict still exits 2
r6="$tmp/repo6"; git init -q "$r6" && cd "$r6" || exit 2
git checkout -q -b trunk; echo one > h.txt; echo 'h.txt merge=union' > .gitattributes; git add -A; git commit -qm base
git checkout -q -b feat; echo pr > h.txt; git commit -qam pr; q2_old=$(git rev-parse HEAD)
git checkout -q trunk; echo other > h.txt; git commit -qam "trunk edits same line"
git checkout -q feat; git merge -q -X ours --no-edit trunk >/dev/null 2>&1
run "$q2_old" "$(git rev-parse HEAD)" trunk
want "q2: tracked merge=union attribute ignored, conflict exits 2" 2 "*ERROR*merge cleanly*"
# The scratch repository is bare with an unborn HEAD, so it reads no tracked
# attributes by itself. These two name a tree to read them from; the empty
# --attr-source must still win.
q2_new=$(git rev-parse HEAD); q2_trunk=$(git rev-parse trunk)
out=$(GIT_ATTR_SOURCE="$q2_trunk" "$script" "$q2_old" "$q2_new" trunk 2>&1); rc=$?
want "q2e: GIT_ATTR_SOURCE with merge=union ignored, conflict exits 2" 2 "*ERROR*merge cleanly*"
git config attr.tree "$q2_trunk"
run "$q2_old" "$q2_new" trunk
git config --unset attr.tree
want "q2t: repo attr.tree with merge=union ignored, conflict exits 2" 2 "*ERROR*merge cleanly*"

# (q3) user-level and system attribute files must not turn a conflict clean
cd "$r3" || exit 2
git checkout -q feat; printf 'other\npr\n' > h.txt; git commit -qam "hand resolution"; c_new=$(git rev-parse HEAD)
echo 'h.txt merge=union' > "$tmp/union-attrs"
printf '[core]\n\tattributesFile = %s\n' "$tmp/union-attrs" > "$tmp/attrs.gitconfig"
out=$(GIT_CONFIG_GLOBAL="$tmp/attrs.gitconfig" "$script" "$c_old" "$c_new" trunk 2>&1); rc=$?
want "q3: core.attributesFile merge=union ignored, conflict exits 2" 2 "*ERROR*merge cleanly*"
mkdir -p "$tmp/xdg/git"; cp "$tmp/union-attrs" "$tmp/xdg/git/attributes"
out=$(XDG_CONFIG_HOME="$tmp/xdg" "$script" "$c_old" "$c_new" trunk 2>&1); rc=$?
want "q3x: user-level git/attributes merge=union ignored, conflict exits 2" 2 "*ERROR*merge cleanly*"
out=$(unset GIT_CONFIG_NOSYSTEM; GIT_CONFIG_SYSTEM="$tmp/attrs.gitconfig" "$script" "$c_old" "$c_new" trunk 2>&1); rc=$?
want "q4: system config core.attributesFile merge=union ignored, conflict exits 2" 2 "*ERROR*merge cleanly*"
out=$(PIC_SHIM=sysattr PIC_SYSATTR="$tmp/union-attrs" PATH="$tmp/shim:$PATH" "$script" "$c_old" "$c_new" trunk 2>&1); rc=$?
want "q5: system gitattributes merge=union ignored, conflict exits 2" 2 "*ERROR*merge cleanly*"

# (r) a type change at the excluded root differs
cd "$r" || exit 2
git checkout -q -b feat-r "$new_a"
git rm -q -r .config; ln -s scripts .config; git add -A; git commit -qm "config becomes symlink"
run "$old" "$(git rev-parse HEAD)" trunk
want "r: excluded root type change differs" 1 "DIFFERS old=*"

# (s) glob and pathspec-magic excludes are refused: the type-change check
# needs a literal path
r_new=$(git rev-parse HEAD)
run --exclude '.conf*' "$old" "$r_new" trunk
want "s: glob exclude exits 2" 2 "*ERROR*literal config path*"
run --exclude ':(glob).config' "$old" "$r_new" trunk
want "s2: pathspec-magic exclude exits 2" 2 "*ERROR*literal config path*"
run --exclude '.config' "$old" "$new_a" trunk
want "s3: literal exclude still carries, new id shown" 0 "CARRY patch-id=* new=*"


# (t) the reviewer's own merge settings must not change the merged tree
r8="$tmp/repo8"; git init -q "$r8" && cd "$r8" || exit 2
git config core.autocrlf false
git checkout -q -b trunk; printf 'a\nb\nc\n' > h.txt; git add -A; git commit -qm base
git checkout -q -b feat; printf 'a\nPR\nc\n' > h.txt; git commit -qam pr; t_old=$(git rev-parse HEAD)
git checkout -q trunk; printf 'a\r\nb\r\nc\r\n' > h.txt; git commit -qam "trunk: CRLF"
git checkout -q -b new trunk; printf 'a\nPR\nc\n' > h.txt; git commit -qam "PR line, trunk CRLF dropped"
git merge -q -s ours --no-edit feat >/dev/null 2>&1; t_new=$(git rev-parse HEAD)
run "$t_old" "$t_new" trunk
want "t0: line-ending revert does not merge cleanly (default config)" 2 "*ERROR*merge cleanly*"
git config merge.renormalize true; git config core.autocrlf true
run "$t_old" "$t_new" trunk
want "t1: merge.renormalize=true with autocrlf does not carry a line-ending revert" 2 "*ERROR*merge cleanly*"
git config --unset merge.renormalize; git config core.autocrlf false

r9="$tmp/repo9"; git init -q "$r9" && cd "$r9" || exit 2
git checkout -q -b trunk; mkdir dir; printf '1\n2\n3\n' > dir/a; printf 'x\ny\n' > dir/b; git add -A; git commit -qm base
git checkout -q -b feat; printf 'new\n' > dir/c; git add -A; git commit -qm pr; u_old=$(git rev-parse HEAD)
git checkout -q trunk; git mv dir newdir; git commit -qm "trunk renames dir"
git checkout -q -b new trunk; mkdir -p newdir; printf 'new\n' > newdir/c; git add -A; git commit -qm "PR file moved"; u_new=$(git rev-parse HEAD)
run "$u_old" "$u_new" trunk
want "t2: directory rename is not followed (default config)" 2 "*ERROR*merge cleanly*"
git config merge.directoryRenames true
run "$u_old" "$u_new" trunk
want "t3: merge.directoryRenames=true does not change the answer" 2 "*ERROR*merge cleanly*"
git config --unset merge.directoryRenames
git checkout -q -b feat2 trunk~1; git rm -q dir/a; git commit -qm "pr deletes a"; u_old2=$(git rev-parse HEAD)
git checkout -q -b new2 trunk; git commit -q --allow-empty -m keep; u_new2=$(git rev-parse HEAD)
run "$u_old2" "$u_new2" trunk
want "t4: rename/delete conflict exits 2 (default config)" 2 "*ERROR*merge cleanly*"
git config merge.renames false
run "$u_old2" "$u_new2" trunk
want "t5: merge.renames=false does not hide a rename/delete conflict" 2 "*ERROR*merge cleanly*"
git config --unset merge.renames; git config diff.renames false
run "$u_old2" "$u_new2" trunk
want "t6: diff.renames=false is covered by merge.renames=true" 2 "*ERROR*merge cleanly*"
git config --unset diff.renames
# rename limit: inexact renames are skipped past the limit, so a rename/delete
# conflict would turn into a clean merge
r10="$tmp/repo10"; git init -q "$r10" && cd "$r10" || exit 2
git checkout -q -b trunk; mkdir dir; for n in 1 2 3; do seq 1 $((n+20)) > dir/f$n; done; git add -A; git commit -qm base
git checkout -q -b feat; git rm -q dir/f1 dir/f2; git commit -qm "pr deletes two"; v_old=$(git rev-parse HEAD)
git checkout -q trunk; git mv dir newdir; for n in 1 2 3; do git mv newdir/f$n newdir/g$n; echo more >> newdir/g$n; done; git commit -qam "trunk renames files and edits"
git checkout -q -b new trunk; git commit -q --allow-empty -m keep; v_new=$(git rev-parse HEAD)
run "$v_old" "$v_new" trunk
want "t7: inexact rename/delete conflict exits 2 (default config)" 2 "*ERROR*merge cleanly*"
git config merge.renameLimit 1; git config diff.renameLimit 1
run "$v_old" "$v_new" trunk
want "t8: merge.renameLimit=1 does not hide a rename/delete conflict" 2 "*ERROR*merge cleanly*"

# (u) caller pathspec switches must not widen the excludes
cd "$r" || exit 2
git checkout -q -b feat-u "$new_a"; ub=$(echo evil | git hash-object -w --stdin); git update-index --add --cacheinfo "100644,$ub,.CONFIG/z"; git commit -qm "case-variant dir"
u_head=$(git rev-parse HEAD)
run "$old" "$u_head" trunk
want "u0: a case-variant directory is a real change" 1 "DIFFERS old=*"
for v in GIT_ICASE_PATHSPECS GIT_GLOB_PATHSPECS GIT_NOGLOB_PATHSPECS GIT_LITERAL_PATHSPECS; do
  out=$(env "$v=1" "$script" "$old" "$u_head" trunk 2>&1); rc=$?
  want "u: $v in the environment is ignored" 1 "DIFFERS old=*"
done

# (v) excludes: a backslash is refused, a trailing slash is stripped
run --exclude '.con\fig' "$old" "$new_a" trunk
want "v: backslash exclude exits 2" 2 "*ERROR*literal config path*"
git checkout -q -b feat-v "$new_a"; rm .config/c.toml; ln -s ../g.txt .config/c.toml; git add -A; git commit -qm "child becomes symlink"
v_head=$(git rev-parse HEAD)
run --exclude '.config/' "$old" "$v_head" trunk
want "v2: trailing-slash exclude compares the root, not its first child" 0 "CARRY patch-id=*"
run --exclude '.config//' "$old" "$v_head" trunk
want "v3: repeated trailing slashes are stripped" 0 "CARRY patch-id=*"


# (w) gitlink changes count, whatever diff.ignoreSubmodules or .gitmodules say
cd "$r" || exit 2
trunk_sha=$(git rev-parse trunk)
git checkout -q -b feat-w "$new_a"
git update-index --add --cacheinfo "160000,1111111111111111111111111111111111111111,vendor/evil"; git commit -qm "add gitlink"
w_add=$(git rev-parse HEAD)
git config diff.ignoreSubmodules all
run "$old" "$w_add" trunk
git config --unset diff.ignoreSubmodules
want "w1: new gitlink differs under repo diff.ignoreSubmodules=all" 1 "DIFFERS old=*"
out=$(GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=diff.ignoreSubmodules GIT_CONFIG_VALUE_0=all "$script" "$old" "$w_add" trunk 2>&1); rc=$?
want "w2: GIT_CONFIG_COUNT diff.ignoreSubmodules=all is ignored" 1 "DIFFERS old=*"
mkdir -p "$tmp/home2"; printf '[diff]\n\tignoreSubmodules = all\n' > "$tmp/home2/.gitconfig"
out=$(HOME="$tmp/home2" GIT_CONFIG_GLOBAL="$tmp/home2/.gitconfig" "$script" "$old" "$w_add" trunk 2>&1); rc=$?
want "w3: global diff.ignoreSubmodules=all is ignored" 1 "DIFFERS old=*"
printf '[diff]\n\tignoreSubmodules = all\n' > "$tmp/inc.cfg"
cp .git/config "$tmp/config.save"
printf '[includeIf "gitdir:**/"]\n\tpath = %s\n' "$tmp/inc.cfg" >> .git/config
run "$old" "$w_add" trunk
cp "$tmp/config.save" .git/config
want "w4: includeIf diff.ignoreSubmodules=all is ignored" 1 "DIFFERS old=*"
out=$(unset GIT_CONFIG_NOSYSTEM; PIC_SHIM=sysconfig PIC_SYSCONFIG="$tmp/home2/.gitconfig" PATH="$tmp/shim:$PATH" "$script" "$old" "$w_add" trunk 2>&1); rc=$?
want "w7: default system config diff.ignoreSubmodules=all is ignored" 1 "DIFFERS old=*"
git checkout -q -b feat-w5 "$old"
git update-index --add --cacheinfo "160000,1111111111111111111111111111111111111111,vendor/evil"; git commit -qm "pr adds gitlink"
w_old=$(git rev-parse HEAD)
git merge -q --no-edit trunk >/dev/null 2>&1; w_ok=$(git rev-parse HEAD)
run "$w_old" "$w_ok" trunk
want "w5: approved gitlink carries across a clean merge" 0 "CARRY patch-id=*"
git update-index --cacheinfo "160000,2222222222222222222222222222222222222222,vendor/evil"; git commit -qm "gitlink moved"
w_bad=$(git rev-parse HEAD)
printf '[submodule "evil"]\n\tpath = vendor/evil\n\tignore = all\n' > .gitmodules
run "$w_old" "$w_bad" trunk
rm -f .gitmodules
want "w6: changed gitlink differs under a worktree .gitmodules ignore=all" 1 "DIFFERS old=*"

# (l2) a replace ref on a tree must not hide the real content
git replace "$(git rev-parse "$new_b^{tree}")" "$(git rev-parse "$new_a^{tree}")"
run "$old" "$new_b" trunk
git replace -d "$(git rev-parse "$new_b^{tree}")" >/dev/null
want "l2: tree replace ref ignored, real tree compared" 1 "DIFFERS old=*"

# (x) shallow history and grafts are refused
git clone -q --depth 1 --branch trunk "file://$r" "$tmp/shallow" || exit 2
runin "$tmp/shallow" HEAD HEAD HEAD
want "x1: shallow repository exits 2" 2 "*ERROR*shallow repository*"
printf '%s\n' "$old" > .git/info/grafts
run "$old" "$new_a" trunk
rm -f .git/info/grafts
want "x2: info/grafts exits 2" 2 "*ERROR: */info/grafts exists*"
printf '%s\n' "$old" > "$tmp/grafts"
out=$(GIT_GRAFT_FILE="$tmp/grafts" "$script" "$old" "$new_a" trunk 2>&1); rc=$?
want "x3: GIT_GRAFT_FILE exits 2" 2 "*ERROR: */grafts exists*"

# (y) objects reached through alternates, and a caller GIT_DIR
git clone -q --shared "$r" "$tmp/shared"
runin "$tmp/shared" "$old" "$new_a" "$trunk_sha"
want "y1: --shared clone carries a clean merge" 0 "CARRY patch-id=*"
runin "$tmp/shared" "$old" "$new_b" "$trunk_sha"
want "y2: --shared clone sees an extra line" 1 "DIFFERS old=*"
mv "$tmp/shared/.git/objects/info/alternates" "$tmp/alternates.save"
out=$(cd "$tmp/shared" && GIT_ALTERNATE_OBJECT_DIRECTORIES="$r/.git/objects" "$script" "$old" "$new_a" "$trunk_sha" 2>&1); rc=$?
mv "$tmp/alternates.save" "$tmp/shared/.git/objects/info/alternates"
want "y3: objects reached through GIT_ALTERNATE_OBJECT_DIRECTORIES" 0 "CARRY patch-id=*"
out=$(cd "$tmp" && GIT_DIR="$r/.git" "$script" "$old" "$new_a" trunk 2>&1); rc=$?
want "y4: GIT_DIR from outside the repository carries" 0 "CARRY patch-id=*"

# (y5) a partial clone does not fetch missing blobs: exit 2, and the error says why
git config uploadpack.allowFilter true
git clone -q --no-checkout --filter=blob:none "file://$r" "$tmp/partial" || exit 2
git config --unset uploadpack.allowFilter
runin "$tmp/partial" "$old" "$new_a" "$trunk_sha"
want "y5: partial clone with missing blobs exits 2, naming the cause" 2 "*ERROR*partial clone*"

# (s256) a SHA-256 repository
r11="$tmp/repo11"; git init -q --object-format=sha256 "$r11" && cd "$r11" || exit 2
git checkout -q -b trunk; echo a > a; git add a; git commit -qm base
git checkout -q -b feat; echo pr > pr; git add pr; git commit -qm pr; h_old=$(git rev-parse HEAD)
git checkout -q trunk; echo b > b; git add b; git commit -qm t
git checkout -q feat; git merge -q --no-edit trunk >/dev/null 2>&1
run "$h_old" HEAD trunk
want "s256: SHA-256 repository carries a clean merge" 0 "CARRY patch-id=*"

# (z) skipped rename detection exits 2: past merge.renameLimit (7000) merge-ort
# skips inexact renames, which turns a rename/delete conflict into a clean merge
r12="$tmp/repo12"; git init -q "$r12" && cd "$r12" || exit 2
awk -v n=7001 'BEGIN {
  c = "t <t@example.invalid> 1577836800 +0000"
  printf "commit refs/heads/trunk\nmark :1\ncommitter %s\ndata 4\nbase\n", c
  for (i = 1; i <= n; i++) { s = sprintf("file %d\nalpha\nbeta\ngamma\ndelta\n", i); printf "M 100644 inline dir/f%d\ndata %d\n%s\n", i, length(s), s }
  printf "commit refs/heads/feat\nmark :2\ncommitter %s\ndata 3\npr\nfrom :1\nD dir\n", c
  printf "M 100644 inline pr.txt\ndata 3\npr\n\n"
  printf "commit refs/heads/trunk\nmark :3\ncommitter %s\ndata 4\nmove\nfrom :1\nD dir\n", c
  for (i = 1; i <= n; i++) { s = sprintf("file %d\nalpha\nbeta\ngamma\ndelta\nmore\n", i); printf "M 100644 inline newdir/g%d\ndata %d\n%s\n", i, length(s), s }
  printf "commit refs/heads/new\nmark :4\ncommitter %s\ndata 4\nnew\nfrom :3\n", c
  printf "M 100644 inline pr.txt\ndata 3\npr\n\n"
}' | git fast-import --quiet || exit 2
run feat new trunk
want "z: skipped rename detection exits 2" 2 "*ERROR*rename detection was skipped*"

# (zz) the scratch repositories are removed
left=$(ls -A "$TMPDIR")
check "zz: scratch repositories removed" $([ -z "$left" ] && echo 0 || echo 1) "left: $left"

if [ "$fails" -ne 0 ]; then echo "selftest: $fails failure(s)"; exit 1; fi
echo "selftest: all cases passed"

# Must-fail runner (PIC_MUTANTS=1): each mutant of the script has to make the
# cases above fail. Layers that back each other up (the scratch repository and
# the explicit pins, flags and environment reset) are mutated together with the
# isolation they back up, so each layer is tested as if the other had failed.
# A single mutant of such a layer survives by design and is not planted:
# --ignore-submodules=none, GIT_CONFIG_GLOBAL=/dev/null, GIT_CONFIG_NOSYSTEM=1
# and the empty --attr-source (the bare scratch repository reads no tracked
# attributes unless GIT_ATTR_SOURCE or attr.tree name a tree). GIT_CONFIG_NOSYSTEM=1
# is the only thing that keeps the default system config file out (the
# environment reset drops GIT_CONFIG_SYSTEM, which makes git read the default
# file), so it is mutated with --ignore-submodules=none and case w7.
# Not mutated, because no case can tell it apart from a layer above it: the
# caller-side GIT_NO_REPLACE_OBJECTS=1 (rev-parse returns the replaced
# commit's own id).
[ "${PIC_MUTANTS:-}" = 1 ] || exit 0
cd "$tmp" || exit 2
: > "$tmp/mutants.txt"
mfails=0
mutant() { # name, sed expression
  local m="$tmp/mutant-$1.sh"
  sed "$2" "$script" > "$m"
  if cmp -s "$m" "$script"; then echo "MUTANT $1: pattern did not apply"; mfails=$((mfails+1)); return; fi
  chmod +x "$m"
  echo "$1" >> "$tmp/mutants.txt"
}
noiso='s/^g() { git --git-dir="\$sg" /g() { git --git-dir="$caller_gd" /'
nosub='s/ --ignore-submodules=none//'
mutant always-carry        's/^if \[ "\$same_rc" -eq 0 \]; then/if true; then/'
mutant swallow-diff-error  's/|| die "git diff failed (new)"/|| true/'
mutant pid-zeros-on-fail   's/|| die "patch-id failed (old)"/|| old_id=000000000000/; s/|| die "patch-id failed (new)"/|| new_id=000000000000/'
mutant no-version-check    's/-lt 42/-lt 0/'
mutant allow-empty-old     's/^if \[ -z "\$old_diff" \]; then/if false; then/'
mutant skip-ancestor-check 's/^if \[ "\$rc" -eq 1 \]; then die "NEW_HEAD.*$/:/'
mutant patch-id-decides    's/^if \[ "\$same_rc" -eq 0 \]; then/if [ "$old_id" = "$new_id" ]; then/'
mutant new-id-from-old     's/new_id=empty;/new_id=$old_id;/'
mutant no-empty-id-guard   's/^  \[ -n "\$out" \] || { echo "patch-id printed nothing.*$/  :/'
mutant single-merge-base   's/^for b in "" \$bases; do$/for b in "$base"; do/'
mutant virtual-base-only   's/^for b in "" \$bases; do$/for b in ""; do/'
mutant no-base-agreement   's/^  elif \[ "\$t" != "\$mt_tree" \]; then die.*$/  else :/'
noattr='s/ --attr-source="\$empty_tree" merge-tree/ merge-tree/'
noscrub='s/GIT_\*) unset "\$v"/GIT_*) :/'
mutant no-attr-source+no-env-scrub  "$noattr; $noscrub"
mutant no-attr-source+no-isolation  "$noattr; $noiso"
mutant no-nosystem+no-submodule-flag 's/ GIT_CONFIG_NOSYSTEM=1 / /'"; $nosub"
mutant no-partial-note     's/^  pc_note=" (this is a partial clone.*$/  :/'
mutant no-attrfile-reset   's/ -c core.attributesFile=\/dev\/null / /'
mutant no-attr-nosystem    's/ GIT_ATTR_NOSYSTEM=1 / /; s/^mt() { GIT_ATTR_NOSYSTEM=1 /mt() { /'
mutant no-glob-refusal     's/^    .*) die "--exclude takes a literal.*$/    :) ;;/'
mutant no-type-check       's/if \[ "\$m1" != "\$m2" \]; then same_rc=1; fi/:/'
mutant no-exclude          's/specs+=(":(top,exclude)\$e")/:/'
mutant version-2-40        's/-lt 42/-lt 40/'
mutant no-backslash-refusal 's/|\*.\\.\*) die/) die/'
mutant no-slash-strip      's/^  while \[ "\${#e}".*$/  :/'
mutant no-isolation        "$noiso"
mutant no-env-scrub        's/GIT_\*) unset "\$v"/GIT_*) :/'
mutant no-submodule-flag+no-isolation   "$nosub; $noiso"
mutant no-submodule-flag+no-env-scrub   "$nosub"'; s/GIT_\*) unset "\$v"/GIT_*) :/'
mutant no-submodule-flag+no-global-null "$nosub"'; s/^export GIT_CONFIG_GLOBAL=\/dev\/null /export /'
mutant no-renormalize-pin+no-isolation  's/-c merge.renormalize=false //'"; $noiso"
mutant no-renames-pin+no-isolation      's/ -c merge.renames=true//'"; $noiso"
mutant no-dirrenames-pin+no-isolation   's/ -c merge.directoryRenames=conflict//'"; $noiso"
mutant no-renamelimit-pin+no-isolation  's/ -c merge.renameLimit=7000//'"; $noiso"
mutant no-shallow-refusal  's/^\[ "\$shallow" = false \] || die.*$/:/'
mutant no-graft-refusal    's/^if \[ -e "\$grafts" \]; then die.*$/:/'
mutant no-env-alternates   's/^if \[ -n "\${GIT_ALTERNATE_OBJECT_DIRECTORIES:-}" \]; then$/if false; then/'
mutant no-rename-skip-check 's/^  if grep -q .rename detection was skipped.*$/  if false; then/'
mutant no-merge-messages   's/ --write-tree --messages / --write-tree /'
mutant no-scratch-cleanup  's/^trap .rm -rf "\$scratch". EXIT$/:/'
jobs=${PIC_JOBS:-4}
xargs -P "$jobs" -I{} bash -c 'PIC_SCRIPT="$1/mutant-$2.sh" PIC_MUTANTS= bash "$3" >"$1/mutant-$2.log" 2>&1; echo $? >"$1/mutant-$2.rc"' _ "$tmp" {} "$self" < "$tmp/mutants.txt"
total=0
while IFS= read -r n; do
  total=$((total+1))
  mrc=$(cat "$tmp/mutant-$n.rc" 2>/dev/null)
  case "$mrc" in
    0) echo "MUTANT $n: SURVIVED"; mfails=$((mfails+1)) ;;
    [1-9]*) echo "MUTANT $n: killed (selftest rc=$mrc)" ;;
    *) echo "MUTANT $n: no result"; mfails=$((mfails+1)) ;;
  esac
done < "$tmp/mutants.txt"
if [ "$mfails" -ne 0 ]; then echo "must-fail: $mfails of $total mutant(s) not killed"; exit 1; fi
echo "must-fail: all $total mutants killed"
