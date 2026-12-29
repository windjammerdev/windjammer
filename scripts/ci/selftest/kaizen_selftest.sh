#!/bin/sh
# kaizen_selftest.sh: every gate aggregated by `ci.sh kaizen` must turn the verdict red when one violation is planted.
#   Run: sh scripts/ci/selftest/kaizen_selftest.sh     (needs wj and the ecosystem packages, as the gates do)
# Works on a scratch clone of HEAD, never on the checkout. A gate that is already red on the clean tree is healed in the scratch
# copy first (a heal that cannot be applied fails the selftest), so its plant is judged against a green start.
# Also pinned here: the exit codes (0 on PASS, 1 on every FAIL), the fail-closed paths (a gate that cannot start reads FAIL; an unknown or
# empty --only, an unknown flag and an empty selection are refused), the default root (the git toplevel, from a subdirectory), and each
# gate's command matching the line scripts/merge_gate.sh runs, grants included.
# Output: one RED/GREEN line per gate, then `kaizen selftest: R red, G green-after-plant, P pinned ok, Q pin failures`; exit 1 when any plant stays
# green, the healed baseline is not PASS or a pin fails.
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../../.." && pwd)
ci="sh $root/scripts/wj/ci.sh"
s=$(mktemp -d "${TMPDIR:-/tmp}/kaizen-selftest.XXXXXX") || exit 4
trap 'rm -rf "$s"' EXIT
git clone -q --local --no-hardlinks "$root" "$s/w" || exit 4
w=$s/w
g() { git -C "$w" -c user.name=selftest -c user.email=selftest@example.invalid "$@"; }
fails=0
# the planted words are built from pieces: the selftest itself is tracked text and a script, so a literal would trip the gates it tests
u=u; l=l; c=car; c=${c}go
british_a="labe$l${l}ed"; british_b="neighbo${u}rs"; british_c="colo${u}r"
base0=$(g rev-parse HEAD)

# put the scratch copy back to HEAD, then heal the gate that is red on the clean tree
reset() {
  g reset -q --hard "$base0" && g clean -fdq
  # the one unguarded cargo test call in scripts/: exempt it with the gate's own marker
  f=$w/scripts/verify-wj-gpu-s1-mutations.sh
  if grep -q "^  $c test --release \\\$args" "$f"; then
    sed -i.bak "s|^\\(  $c test --release \\\$args.*\\)\$|\\1 # zero-test-ok: kaizen selftest heal|" "$f" && rm -f "$f.bak"
  fi
  g add -A && g commit -q --allow-empty -m heal
}
verdict() { (cd "$root" && $ci kaizen --root "$w" ${1:+--only "$1"} 2>&1 | grep -E '^(GATE|KAIZEN)'); }
rc_of() { (cd "$root" && $ci kaizen "$@" >/dev/null 2>&1; echo $?); }

reset
base=$(verdict | tail -1)
echo "healed baseline: $base"
[ "$base" = "KAIZEN: PASS" ] || { echo "FAIL baseline is not PASS after the heals"; verdict; exit 1; }

red=0
plant() { # NAME  (the plant is done by the caller before this call)
  if [ "$(g rev-list --count "$base0..HEAD")" -lt 2 ]; then echo "GREEN $1: the plant changed nothing"; fails=$((fails + 1)); return; fi
  v=$(verdict "$1" | tail -1)
  if [ "$v" = "KAIZEN: FAIL 1 of 1" ]; then echo "RED   $1: planted violation turned the verdict red"; red=$((red + 1))
  else echo "GREEN $1: planted violation left the verdict at '$v'"; fails=$((fails + 1)); fi
}

reset; printf '# note\n\nThe %s of the page.\n' "$british_c" > "$w/docs/zz-kaizen-plant.md"; g add -A; g commit -q -m plant; plant us_english
reset; printf 'not a fragment\n' > "$w/changelog.d/zz-kaizen-plant.md"; g add -A; g commit -q -m plant; plant changelog_fragments
reset; mkdir -p "$w/tests/zz_kaizen_plant"; printf '// orphan\n' > "$w/tests/zz_kaizen_plant/orphan_test.rs"; g add -A; g commit -q -m plant; plant orphan_tests
reset; printf 'zzdep = { path = "../zz", version = "9.9.9" }\n' >> "$w/crates/windjammer-lsp/Cargo.toml"; g add -A; g commit -q -m plant; plant versions
reset; sed -i.bak 's/"commit": *"[0-9a-f]\{40\}"/"commit": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"/' "$w/results/fmt.json" && rm -f "$w/results/fmt.json.bak"; g add -A; g commit -q -m plant; plant release_scorecard
reset; printf '#!/bin/sh\n%s test --release --test all -- some_filter\n' "$c" > "$w/scripts/zz-kaizen-plant.sh"; g add -A; g commit -q -m plant; plant zero_test_guard

# ---- pins: exit codes, fail-closed paths, default root, merge_gate parity ---------------------------------------------------------------
pins=0; pinfail=0
pin() { # NAME GOT WANT
  if [ "$2" = "$3" ]; then pins=$((pins + 1)); echo "PIN   $1"; else pinfail=$((pinfail + 1)); echo "PINFAIL $1: got '$2', want '$3'"; fi
}
reset
pin "rc 0 on the healed baseline" "$(rc_of --root "$w")" 0
pin "rc 1 on a planted red" "$(printf 'not a fragment\n' > "$w/changelog.d/zz-kaizen-plant.md"; (cd "$root" && $ci kaizen --root "$w" --only changelog_fragments >/dev/null 2>&1; echo $?))" 1
rm -f "$w/changelog.d/zz-kaizen-plant.md"
pin "a gate that cannot start reads FAIL, rc 1" "$(cd "$root" && $ci kaizen --root "$s/nonexistent" --only versions 2>&1 | grep -E '^KAIZEN'; $ci kaizen --root "$s/nonexistent" --only versions >/dev/null 2>&1; echo $?)" "KAIZEN: FAIL 1 of 1
1"
pin "a gate that cannot start names its exit status" "$(cd "$root" && $ci kaizen --root "$s/nonexistent" --only versions 2>&1 | grep -E '^GATE')" "GATE versions: FAIL (exit 1)"
# a gate command that exits 127 (command not found) is FAIL: WJ names a wrapper that exits 127 for this one gate
bin_dir=$s/nowj; mkdir -p "$bin_dir"; real_wj=$(command -v "${WJ:-wj}")
printf '#!/bin/sh\ncase "$*" in *check_versions.wj*) exit 127;; esac\nexec "%s" "$@"\n' "$real_wj" > "$bin_dir/wj"; chmod +x "$bin_dir/wj"
pin "exit 127 from a gate reads FAIL, rc 1" "$(cd "$root" && WJ=$bin_dir/wj $ci kaizen --root "$w" --only versions 2>&1 | grep -E '^(GATE|KAIZEN)'; WJ=$bin_dir/wj $ci kaizen --root "$w" --only versions >/dev/null 2>&1; echo $?)" "GATE versions: FAIL (exit 127)
KAIZEN: FAIL 1 of 1
1"
# a spawn error (sh cannot be found: the wrapper empties PATH before wj runs ci.wj) is FAIL, never PASS
printf '#!/bin/sh\nPATH=/nonexistent exec "%s" "$@"\n' "$real_wj" > "$bin_dir/wjnp"; chmod +x "$bin_dir/wjnp"
pin "a gate that cannot be spawned reads FAIL, rc 1" "$(cd "$root" && WJ=$bin_dir/wjnp $ci kaizen --root "$w" --only versions 2>&1 | grep -E '^(GATE|KAIZEN)'; WJ=$bin_dir/wjnp $ci kaizen --root "$w" --only versions >/dev/null 2>&1; echo $?)" "GATE versions: FAIL (exit 127)
KAIZEN: FAIL 1 of 1
1"
pin "--only bogus is refused" "$(cd "$root" && $ci kaizen --root "$w" --only bogus 2>&1 | grep -E '^(GATE|KAIZEN)'; $ci kaizen --root "$w" --only bogus >/dev/null 2>&1; echo $?)" "KAIZEN: FAIL unknown gate 'bogus'
1"
pin "--only versions,bogus is refused, nothing runs" "$(cd "$root" && $ci kaizen --root "$w" --only versions,bogus 2>&1 | grep -E '^(GATE|KAIZEN)'; $ci kaizen --root "$w" --only versions,bogus >/dev/null 2>&1; echo $?)" "KAIZEN: FAIL unknown gate 'bogus'
1"
pin "--only with no value is refused" "$(rc_of --root "$w" --only)" 1
pin "--only with an empty value is refused" "$(rc_of --root "$w" --only '')" 1
pin "an unknown flag is refused" "$(rc_of --root "$w" --only versions --verbos)" 1
# default root: the git toplevel, so a subdirectory works
pin "default root works from a subdirectory" "$(cd "$w/docs" && WJ_CI_ROOT=$root sh "$root/scripts/wj/ci.sh" kaizen --only versions 2>&1 | grep -E '^(GATE|KAIZEN)'; cd "$w/docs" && WJ_CI_ROOT=$root sh "$root/scripts/wj/ci.sh" kaizen --only versions >/dev/null 2>&1; echo $?)" "GATE versions: PASS
KAIZEN: PASS
0"
pin "outside a checkout and without --root is refused" "$(cd "$s" && WJ_CI_ROOT=$root sh "$root/scripts/wj/ci.sh" kaizen --only versions >/dev/null 2>&1; echo $?)" 1
# parity with scripts/merge_gate.sh: the command after `wj run`, grants included
list=$(cd "$root" && $ci kaizen --list)
want_after_run() { # script name as merge_gate.sh writes it -> text after `run `
  grep -F "$1" "$root/scripts/merge_gate.sh" | grep -E '^step ' | head -1 | sed -E 's/^step "[^"]*" +(wj|"\$WJ") run //'
}
kz_after_run() { printf '%s\n' "$list" | grep "^$1|" | sed -E 's/^[^|]*\|[^ ]* run //'; }
for pair in us_english:scripts/wj/us_english_gate.wj:. changelog_fragments:scripts/wj/changelog_collect.wj:--check orphan_tests:scripts/wj/check_orphan_tests.wj release_scorecard:scripts/wj/release_scorecard.wj:--check; do
  n=${pair%%:*}; rest=${pair#*:}; sc=${rest%%:*}
  pin "$n runs as merge_gate.sh runs it" "$(kz_after_run "$n")" "$(want_after_run "$sc"; true)"
done
pin "zero_test_guard runs as merge_gate.sh runs it" "$(printf '%s\n' "$list" | sed -n 's/^zero_test_guard|//p')" "$(grep -E '^step .* sh scripts/lib/zero-test-gate.sh$' "$root/scripts/merge_gate.sh" | sed -E 's/^step "[^"]*" +//')"
pin "versions is not in merge_gate.sh and takes no grants" "$(grep -c check_versions "$root/scripts/merge_gate.sh"; printf '%s\n' "$list" | grep '^versions|' | grep -c -- '--allow')" "0
0"

echo "kaizen selftest: $red red, $fails green-after-plant, $pins pinned ok, $pinfail pin failures"
[ "$fails" = 0 ] && [ "$pinfail" = 0 ]
