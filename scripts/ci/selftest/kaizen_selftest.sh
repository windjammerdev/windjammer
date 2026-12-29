#!/bin/sh
# kaizen_selftest.sh: every gate aggregated by `ci.sh kaizen` must turn the verdict red when one violation is planted.
#   Run: WJ_ALLOW_STALE_WJ=1 sh scripts/ci/selftest/kaizen_selftest.sh     (needs wj and the ecosystem packages, as the gates do)
# Works on a scratch clone of HEAD, never on the checkout. A gate that is already red on the clean tree is healed in the scratch
# copy first (a heal that cannot be applied fails the selftest), so its plant is judged against a green start.
# Output: one RED/GREEN line per gate, then `kaizen selftest: R red, G green-after-plant`; exit 1 when any plant stays green or the
# healed baseline is not PASS.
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

# put the scratch copy back to HEAD, then heal the gates that are red on the clean tree
reset() {
  g reset -q --hard "$base0" && g clean -fdq
  for f in changelog.d/component-button-labels.md docs/design/heuristics-to-zero.md; do
    [ -f "$w/$f" ] && sed -i.bak -e "s/$british_a/labeled/g" -e "s/$british_b/neighbors/g" "$w/$f" && rm -f "$w/$f.bak"
  done
  # the one unguarded cargo test call in scripts/: exempt it with the gate's own marker
  f=$w/scripts/verify-wj-gpu-s1-mutations.sh
  if grep -q "^  $c test --release \\\$args" "$f"; then
    sed -i.bak "s|^\\(  $c test --release \\\$args.*\\)\$|\\1 # zero-test-ok: kaizen selftest heal|" "$f" && rm -f "$f.bak"
  fi
  g add -A && g commit -q --allow-empty -m heal
}
verdict() { (cd "$root" && $ci kaizen --root "$w" ${1:+--only "$1"} 2>&1 | grep -E '^(GATE|KAIZEN)'); }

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

echo "kaizen selftest: $red red, $fails green-after-plant"
[ "$fails" = 0 ]
