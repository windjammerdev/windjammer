#!/bin/sh
# Must-fail fixture for shard.wj over a split test crate: the consolidated tests are several shard targets (`all`, `all_1`, ...),
# and every test of every shard target is in the expected and executed sets of exactly one suite shard. Run from the repo root:
#   WJ=path/to/wj sh scripts/ci/selftest/shard_split_selftest.sh
# A shard.wj that lists or runs only `all` misses the tests of all_1 and fails case 1; one that skips a shard target it cannot
# list fails case 2; one that runs every shard target for a `tests` selector fails case 3; one without the shrink gate fails case 4;
# one that passes suite shard 0 with no baseline, a comment-only one, or on macOS without the gate fails case 5.
WJ=${WJ:-wj}
D=$(cd "$(dirname "$0")" && pwd)
T=${TMPDIR:-/tmp}/shard-split.$$
mkdir -p "$T/fake/shards" && trap 'rm -rf "$T"' EXIT
cp "$D/cargo.sh" "$T/fake/cargo.sh"
# `docs_truth` is a [[test]] that is not a shard target; `all_x` is not one either (the suffix is not a number)
printf '[[test]]\nname = "all"\npath = "tests/all.rs"\n\n[[test]]\nname = "docs_truth"\npath = "tests/docs_truth.rs"\n\n[[test]]\nname = "all_1"\npath = "tests/all_1.rs"\n\n[[test]]\nname = "all_x"\npath = "tests/all_x.rs"\n' > "$T/Cargo.toml"
printf 'a_test::x\na_test::y\nmulti_target_tests::m\n' > "$T/fake/shards/all.txt"
printf 'b_test::z\nbug_a_test::k\nc_test::w\nd_test::v\n' > "$T/fake/shards/all_1.txt"
printf 'docs_truth::never\n' > "$T/fake/shards/docs_truth.txt"
: > "$T/fake/none.txt"
# the shrink gate's baseline for the tests above (case 4 checks that --write-module-counts writes the same lines)
want_counts='a_test 2
b_test 1
bug_a_test 1
c_test 1
d_test 1
multi_target_tests 1'
mkdir -p "$T/.config"
printf '# baseline\n%s\n' "$want_counts" > "$T/.config/test-module-counts.txt"
OS=ubuntu-latest
shard() { # K N OUT [extra args...]
    k=$1; n=$2; o=$3; shift 3
    (cd "$T" && FAKE_SHARD_DIR="$T/fake/shards" FAKE_TESTS="$T/fake/none.txt" FAKE_FAIL='' FAKE_MUTANTS=0 FAKE_ARGS_LOG="$T/args.log" \
        "$WJ" run --interpret --allow process --allow fs.read --allow fs.write --allow env.read \
        "$D/../shard.wj" --kind "$@" --shard "$k" --of "$n" --os "$OS" --out "$o" --cargo "sh $T/fake/cargo.sh" --tested-sha abc >"$o.log" 2>&1)
}
fail=0
# 1. two suite shards cover the seven tests of both shard targets, each test exactly once, and never run docs_truth
: > "$T/args.log"; : > "$T/exec.txt"; rcs=""
for k in 0 1; do
    shard "$k" 2 "$T/s$k.json" suite; rcs="$rcs$?"
    jq -r '.executed[]' "$T/s$k.json" >> "$T/exec.txt" 2>/dev/null
done
cat "$T/fake/shards/all.txt" "$T/fake/shards/all_1.txt" | sort > "$T/want.txt"
if [ "$rcs" = 00 ] && sort "$T/exec.txt" | cmp -s - "$T/want.txt" && ! grep -q docs_truth "$T/args.log"; then
    echo "PASS suite shards ran every test of all and all_1 once (exit $rcs)"
else echo "FAIL suite over a split crate: exits $rcs, executed $(sort "$T/exec.txt" | tr '\n' ' ')"; cat "$T/s0.json.log" "$T/s1.json.log"; fail=1; fi
# 2. a shard target that does not build is a problem (exit 1), never a smaller listed set
shard 0 1 "$T/b.json" suite; rc_ok=$?
(cd "$T" && FAKE_BUILD_FAIL=all_1 FAKE_SHARD_DIR="$T/fake/shards" FAKE_TESTS="$T/fake/none.txt" FAKE_FAIL='' FAKE_MUTANTS=0 \
    "$WJ" run --interpret --allow process --allow fs.read --allow fs.write --allow env.read \
    "$D/../shard.wj" --kind suite --shard 0 --of 1 --os ubuntu-latest --out "$T/bf.json" --cargo "sh $T/fake/cargo.sh" --tested-sha abc >"$T/bf.log" 2>&1); rc=$?
if [ $rc_ok = 0 ] && [ $rc = 1 ] && jq -r '.problems[]' "$T/bf.json" | grep -q "shard target all_1: --list found no tests"; then
    echo "PASS a shard target that does not build fails the shard (rc 1)"
else echo "FAIL unbuildable shard target: rc $rc (whole crate rc $rc_ok)"; cat "$T/bf.log"; fail=1; fi
# 3. a tests selector runs only the shard target that holds it
: > "$T/args.log"
shard 0 1 "$T/t.json" tests --names c_test; rc=$?
runs=$(grep -c . "$T/args.log")
if [ $rc = 0 ] && [ "$runs" = 1 ] && grep -q -- "--test all_1 " "$T/args.log" && [ "$(jq -r '.executed|join(",")' "$T/t.json")" = "c_test::w" ]; then
    echo "PASS tests:c_test ran all_1 only"
else echo "FAIL tests:c_test: rc $rc, $runs cargo test run(s): $(cat "$T/args.log")"; fail=1; fi
# 4. the shrink gate: --write-module-counts writes the baseline; suite shard 0 fails when a module lists fewer tests than its
#    line, or none, and passes when a module lists more
(cd "$T" && FAKE_SHARD_DIR="$T/fake/shards" FAKE_TESTS="$T/fake/none.txt" "$WJ" run --interpret --allow process --allow fs.read \
    --allow fs.write --allow env.read "$D/../shard.wj" --write-module-counts "$T/counts.txt" --cargo "sh $T/fake/cargo.sh" >"$T/w.log" 2>&1); rc=$?
if [ $rc = 0 ] && [ "$(grep -v '^#' "$T/counts.txt")" = "$want_counts" ]; then echo "PASS --write-module-counts wrote the per-module counts"
else echo "FAIL --write-module-counts: rc $rc"; cat "$T/w.log" "$T/counts.txt"; fail=1; fi
printf '# baseline\na_test 1\nc_test 2\ngone_test 3\n' > "$T/.config/test-module-counts.txt"
shard 0 2 "$T/g0.json" suite; rc0=$?
shard 1 2 "$T/g1.json" suite; rc1=$?
probs=$(jq -r '.problems[]' "$T/g0.json" 2>/dev/null)
if [ $rc0 = 1 ] && [ $rc1 = 0 ] && echo "$probs" | grep -q '^module c_test lists 1 tests, the baseline 2' \
    && echo "$probs" | grep -q '^module gone_test lists no tests, the baseline 3' && ! echo "$probs" | grep -q 'a_test'; then
    echo "PASS a shrunk or vanished module fails suite shard 0 (rc $rc0); a grown one does not"
else echo "FAIL shrink gate: shard 0 rc $rc0, shard 1 rc $rc1, problems: $probs"; fail=1; fi
cp "$T/counts.txt" "$T/.config/test-module-counts.txt"
shard 0 2 "$T/g2.json" suite; rc=$?
if [ $rc = 0 ]; then echo "PASS the written baseline passes"; else echo "FAIL the written baseline: rc $rc $(jq -c .problems "$T/g2.json")"; fail=1; fi
# 5. suite shard 0 fails without a baseline, or with one that names no module; macOS enforces it too (its runners list every
#    Linux test: the only OS-specific test attributes are cfg(unix), cfg(windows) and one macOS-only test); Windows does not
mv "$T/.config/test-module-counts.txt" "$T/counts.keep"
shard 0 2 "$T/m0.json" suite; rc_missing=$?
missing=$(jq -r '.problems[]' "$T/m0.json" 2>/dev/null)
printf '# only a header\n\n' > "$T/.config/test-module-counts.txt"
shard 0 2 "$T/m1.json" suite; rc_empty=$?
empty=$(jq -r '.problems[]' "$T/m1.json" 2>/dev/null)
if [ $rc_missing = 1 ] && echo "$missing" | grep -q '^.config/test-module-counts.txt: missing' \
    && [ $rc_empty = 1 ] && echo "$empty" | grep -q '^.config/test-module-counts.txt: names no module'; then
    echo "PASS suite shard 0 fails with no baseline (rc $rc_missing) and with a comment-only one (rc $rc_empty)"
else echo "FAIL a missing or comment-only baseline: rc $rc_missing ($missing), rc $rc_empty ($empty)"; fail=1; fi
printf '# baseline\nc_test 2\n' > "$T/.config/test-module-counts.txt"
OS=macos-latest; shard 0 2 "$T/mac.json" suite; rc_mac=$?
OS=windows-latest; shard 0 2 "$T/win.json" suite; rc_win=$?
OS=ubuntu-latest
if [ $rc_mac = 1 ] && jq -r '.problems[]' "$T/mac.json" | grep -q '^module c_test lists 1 tests, the baseline 2' && [ $rc_win = 0 ]; then
    echo "PASS the shrink gate holds on macOS suite shard 0 (rc $rc_mac), not on Windows (rc $rc_win)"
else echo "FAIL shrink gate by OS: macOS rc $rc_mac, Windows rc $rc_win, macOS problems: $(jq -c .problems "$T/mac.json")"; fail=1; fi
mv "$T/counts.keep" "$T/.config/test-module-counts.txt"
# 6. --check-module-counts runs the same gate outside a shard (scripts/merge_gate.sh, scripts/wj/check_test_ratchet.wj)
counts() { (cd "$T" && FAKE_SHARD_DIR="$T/fake/shards" FAKE_TESTS="$T/fake/none.txt" "$WJ" run --interpret --allow process --allow fs.read \
    --allow env.read "$D/../shard.wj" --check-module-counts --cargo "sh $T/fake/cargo.sh" >"$T/c.log" 2>&1); }
counts; rc_ok=$?
printf '# baseline\nc_test 2\n' > "$T/.config/test-module-counts.txt"
counts; rc_shrunk=$?
if [ $rc_ok = 0 ] && [ $rc_shrunk = 1 ] && grep -q 'module c_test lists 1 tests, the baseline 2' "$T/c.log"; then
    echo "PASS --check-module-counts passes the written baseline (rc $rc_ok) and fails a shrunk module (rc $rc_shrunk)"
else echo "FAIL --check-module-counts: rc $rc_ok on the baseline, rc $rc_shrunk on a shrunk module"; cat "$T/c.log"; fail=1; fi
mv "$T/.config/test-module-counts.txt" "$T/counts.keep"
counts; rc=$?
if [ $rc = 1 ] && grep -q 'test-module-counts.txt: missing' "$T/c.log"; then echo "PASS --check-module-counts fails without a baseline (rc $rc)"
else echo "FAIL --check-module-counts without a baseline: rc $rc"; cat "$T/c.log"; fail=1; fi
mv "$T/counts.keep" "$T/.config/test-module-counts.txt"
exit $fail
