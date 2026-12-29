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

# put the scratch copy back to HEAD, then heal the gates that are red on the clean tree
reset() {
  g reset -q --hard HEAD && g clean -fdq
  for f in changelog.d/component-button-labels.md docs/design/heuristics-to-zero.md; do
    [ -f "$w/$f" ] && sed -i.bak -e 's/labelled/labeled/g' -e 's/neighbours/neighbors/g' "$w/$f" && rm -f "$w/$f.bak"
  done
  # the one unguarded cargo test call in scripts/: exempt it with the gate's own marker
  f=$w/scripts/verify-wj-gpu-s1-mutations.sh
  if grep -q '^  cargo test --release \$args' "$f"; then
    sed -i.bak 's|^  cargo test --release \$args|  # zero-test-ok: kaizen selftest heal\n  cargo test --release $args|' "$f" && rm -f "$f.bak"
  fi
  g add -A
}
verdict() { (cd "$root" && $ci kaizen --root "$w" ${1:+--only "$1"} 2>&1 | grep -E '^(GATE|KAIZEN)'); }

reset
base=$(verdict | tail -1)
echo "healed baseline: $base"
[ "$base" = "KAIZEN: PASS" ] || { echo "FAIL baseline is not PASS after the heals"; verdict; exit 1; }

red=0
plant() { # NAME  (the plant is done by the caller before this call)
  v=$(verdict "$1" | tail -1)
  if [ "$v" = "KAIZEN: FAIL 1 of 1" ]; then echo "RED   $1: planted violation turned the verdict red"; red=$((red + 1))
  else echo "GREEN $1: planted violation left the verdict at '$v'"; fails=$((fails + 1)); fi
}

reset; printf '# note\n\nThe colour of the page.\n' > "$w/docs/zz-kaizen-plant.md"; g add -A; plant us_english
reset; printf 'not a fragment\n' > "$w/changelog.d/zz-kaizen-plant.md"; g add -A; plant changelog_fragments
reset; printf '// orphan\n' > "$w/tests/zz_kaizen_plant_orphan_test.rs"; g add -A; plant orphan_tests
reset; c=$(ls "$w"/crates/*/Cargo.toml | head -1); sed -i.bak '0,/^version = "[^"]*"/s//version = "9.9.9"/' "$c" && rm -f "$c.bak"; g add -A; plant versions
reset; printf '\nhand edit\n' >> "$w/docs/RELEASE_SCORECARD.md"; g add -A; plant release_scorecard
reset; printf '#!/bin/sh\ncargo test --release --test all -- some_filter\n' > "$w/scripts/zz-kaizen-plant.sh"; g add -A; plant zero_test_guard

echo "kaizen selftest: $red red, $fails green-after-plant"
[ "$fails" = 0 ]
