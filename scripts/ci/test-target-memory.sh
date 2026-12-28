#!/usr/bin/env bash
# Peak memory of each compile in `cargo test --no-run`, against named per-target ceilings.
#
#   test-target-memory.sh measure [--jobs N] [--profile P] [--out FILE]   rebuild the windjammer package's targets (profile P,
#                                                         default dev; CI builds release), write one row per compile
#                                                         to FILE (default: test-target-memory.txt in cargo's target dir)
#   test-target-memory.sh check --measured FILE [--ceilings FILE] [--ceiling KEY=MB]...
#   test-target-memory.sh run [--jobs N] [--profile P] [--ceiling KEY=MB]...   measure, then check
#   test-target-memory.sh --selftest                          check-only cases, with must-fail ones; no build
#
# A row is `KEY RSS_KB SECONDS` (SECONDS, the compile's wall time, is reported, not checked). KEY is KIND:NAME, KIND one of lib, bin, build, test (a tests/ target), lib-test, bin-test
# (a crate's own unit tests). RSS is the compile's peak resident set from GNU time (`%M`, the same number as the
# "Maximum resident set size" line of `time -v`): rustc, and the linker it runs.
# Ceilings file: `KEY MB` per line, `#` comments. `*` is the ceiling for every key not named. A named key that was
# not measured fails too (a renamed or removed target leaves no stale ceiling). `--ceiling KEY=MB` overrides one row.
# Exit: 0 all under, 1 a compile over its ceiling or a stale ceiling, 2 usage or measurement error.
# Linux only (GNU time at /usr/bin/time). Run from any directory; it works in the repository root.
set -u
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
CEILINGS_DEFAULT="$here/test-target-memory-ceilings.txt"
# Temp files and directories, removed however the script exits (a `die` included).
tmp_paths=()
trap 'rm -rf ${tmp_paths[@]+"${tmp_paths[@]}"}' EXIT

# Wrapper mode: cargo runs `$0 RUSTC ARGS...` through RUSTC_WORKSPACE_WRAPPER; one row is appended per compile.
if [ -n "${WJ_TTM_LOG:-}" ]; then
  rustc=$1; shift
  name=""; types=""; is_test=0; src=""; prev=""
  for a in "$@"; do
    case "$prev" in --crate-name) name=$a ;; --crate-type) types="$types $a" ;; esac
    case "$a" in --test) is_test=1 ;; *.rs) [ -z "$src" ] && src=$a ;; esac
    prev=$a
  done
  # no crate name, or cargo's `___` probe (--print): not a compile of a target
  case "$name" in ""|___) exec "$rustc" "$@" ;; esac
  if [ $is_test = 1 ]; then
    case "$src" in tests/*|*/tests/*) kind=test ;; */lib.rs|src/lib.rs) kind=lib-test ;; *) kind=bin-test ;; esac
  else
    case "$name" in build_script_*) kind=build ;; *) case " $types " in *" bin "*) kind=bin ;; *) kind=lib ;; esac ;; esac
  fi
  t=$(mktemp); tmp_paths+=("$t")
  /usr/bin/time -f '%M %e' -o "$t" "$rustc" "$@"; rc=$?
  echo "$kind:$name $(tail -1 "$t")" >> "$WJ_TTM_LOG"
  exit $rc
fi

die() { echo "test-target-memory: $*" >&2; exit 2; }

# The default --out: in cargo's target directory, CARGO_TARGET_DIR when set, else what `cargo metadata` reports.
default_out() {
  local dir=${CARGO_TARGET_DIR:-}
  if [ -z "$dir" ]; then
    dir=$(cd "$root" && cargo metadata --format-version 1 --no-deps 2>/dev/null |
      sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')
  fi
  [ -n "$dir" ] || die "no target directory: set CARGO_TARGET_DIR or pass --out"
  echo "$dir/test-target-memory.txt"
}

# check MEASURED CEILINGS [KEY=MB ...]: prints one verdict line per row, exits 0/1.
check() {
  local measured=$1 ceilings=$2; shift 2
  [ -s "$measured" ] || die "no measurements in $measured"
  [ -f "$ceilings" ] || die "no ceilings file $ceilings"
  awk -v overrides="$*" '
    FNR == 1 { file++ }
    file == 1 { sub(/#.*/, ""); if (NF == 0) next
                if (NF != 2 || $2 !~ /^[0-9]+$/) { print "1 BAD ceiling line: " $0; bad = 1; next }
                if ($1 in ceil) { print "1 BAD duplicate ceiling for " $1; bad = 1 }
                ceil[$1] = $2; next }
    file == 2 { if (NF < 2 || NF > 3 || $2 !~ /^[0-9]+$/) { print "1 BAD measurement line: " $0; bad = 1; next }
                if (!($1 in kb) || $2 > kb[$1]) kb[$1] = $2; next }
    END {
      n = split(overrides, ov, " ")
      for (i = 1; i <= n; i++) { split(ov[i], kv, "="); if (kv[2] !~ /^[0-9]+$/) { print "1 BAD --ceiling " ov[i]; bad = 1 } else ceil[kv[1]] = kv[2] }
      if (bad) exit 2
      if (!("*" in ceil)) { print "1 BAD ceilings: no * row"; exit 2 }
      for (k in kb) {
        c = (k in ceil) ? ceil[k] : ceil["*"]; src = (k in ceil) ? k : "*"
        mb = int((kb[k] + 1023) / 1024)
        if (mb > c) { printf "1 OVER  %-34s %6d MB > ceiling %d MB (%s)\n", k, mb, c, src; over++ }
        else        { printf "1 ok    %-34s %6d MB <= ceiling %d MB (%s)\n", k, mb, c, src }
      }
      for (k in ceil) if (k != "*" && !(k in kb)) { printf "1 STALE %-34s ceiling %d MB names no measured compile\n", k, ceil[k]; over++ }
      if (over) { printf "2 RED: %d compile(s) over their ceiling or stale\n", over; exit 1 }
      print "2 GREEN: every compile is under its ceiling"
    }' "$ceilings" "$measured" | sort -k1,1n -k3,3 | sed 's/^[12] //' 
  return "${PIPESTATUS[0]}"
}

measure() {
  local jobs=$1 out=$2 profile=$3
  case "$out" in /*) ;; *) out=$PWD/$out ;; esac
  { mkdir -p "$(dirname "$out")" && : > "$out"; } 2>/dev/null || die "cannot write $out"
  /usr/bin/time -f %M -o /dev/null true 2>/dev/null || die "needs GNU time at /usr/bin/time"
  [ -z "${RUSTC_WRAPPER:-}" ] || die "RUSTC_WRAPPER is set; unset it (its own memory would not be measured the same way)"
  cd "$root" || die "no repository root"
  # Every unit of the windjammer package (lib, bins, build script, all test targets) compiles again; dependencies are kept.
  cargo clean -q -p windjammer --profile "$profile" || die "cargo clean -p windjammer failed"
  local log; log=$(mktemp); tmp_paths+=("$log")
  if ! WJ_TTM_LOG=$out RUSTC_WORKSPACE_WRAPPER="$here/$(basename "$0")" cargo test -q -j "$jobs" --profile "$profile" --no-run >"$log" 2>&1; then
    tail -20 "$log" >&2; die "cargo test --no-run failed"
  fi
  echo "# sha $(git rev-parse HEAD 2>/dev/null) | $(rustc -V) | profile $profile | -j $jobs | $(nproc) cores" >&2
  sort -k2 -rn "$out" | awk '{ printf "%-36s %6d MB %7.1f s\n", $1, int(($2 + 1023) / 1024), $3 }' >&2
}

selftest() {
  local d; d=$(mktemp -d) || die "mktemp -d failed"; tmp_paths+=("$d"); local fails=0
  cat > "$d/m" <<'M'
test:all 2000000
test:all 1500000
test:docs_truth 900000
lib:windjammer 3000000
M
  printf '%s\n' '# comment' 'test:all 2000' '* 3000' > "$d/c"
  expect() { # expect RC LABEL -- ARGS...
    local want=$1 label=$2; shift 3
    local got; ( check "$@" ) > "$d/out" 2>&1; got=$?
    if [ "$got" = "$want" ]; then echo "pass  $label (exit $got)"; else echo "FAIL  $label: exit $got, want $want"; cat "$d/out"; fails=$((fails + 1)); fi
  }
  expect 0 "all at 1954 MB (the larger row) under 2000"         -- "$d/m" "$d/c"
  expect 1 "must fail: all with its ceiling lowered to 1000"     -- "$d/m" "$d/c" test:all=1000
  expect 1 "must fail: a ceiling between the two all rows (the larger row counts)" -- "$d/m" "$d/c" test:all=1700
  expect 1 "must fail: an unnamed key over the * ceiling"        -- "$d/m" "$d/c" '*=1000'
  printf '%s\n' 'test:gone 100' '* 9000' > "$d/c2"
  expect 1 "must fail: a named ceiling that matches no compile"  -- "$d/m" "$d/c2" test:all=9000
  printf '%s\n' 'test:all 2000' 'test:all 2100' '* 3000' > "$d/c5"
  expect 2 "refused: a key with two ceilings"                    -- "$d/m" "$d/c5"
  local got; "$0" check --measured "$d/m" --ceilings "$d/c" > "$d/out" 2>&1; got=$?
  if [ "$got" = 0 ]; then echo "pass  check through argument parsing with no --ceiling (exit 0)"; else echo "FAIL  check with no --ceiling: exit $got, want 0"; cat "$d/out"; fails=$((fails + 1)); fi
  printf '%s\n' 'test:all 2000' > "$d/c3"
  expect 2 "refused: no * row"                                   -- "$d/m" "$d/c3"
  printf '%s\n' 'test:all lots' '* 9000' > "$d/c4"
  expect 2 "refused: a ceiling that is not a whole number"       -- "$d/m" "$d/c4"
  : > "$d/empty"
  expect 2 "refused: no measurements"                            -- "$d/empty" "$d/c"
  grep -q 'OVER  test:all .* > ceiling 1000 MB (test:all)' <(check "$d/m" "$d/c" test:all=1000) \
    && echo "pass  the red line names the target, its MB and the ceiling" || { echo "FAIL  red line text"; fails=$((fails + 1)); }
  # measure stops before any build when --out cannot be written; a stub cargo stands in, so no build runs either way.
  mkdir -p "$d/bin"; printf '%s\n' '#!/bin/sh' 'exit 0' > "$d/bin/cargo"; chmod +x "$d/bin/cargo"
  local o
  for o in "$d" "$d/m/out.txt"; do
    local what="that is a directory"; [ "$o" = "$d" ] || what="under a regular file"
    PATH="$d/bin:$PATH" "$0" measure --out "$o" > "$d/out" 2>&1; got=$?
    if [ "$got" = 2 ] && grep -q "cannot write $o" "$d/out"; then echo "pass  must fail: measure with an --out $what (exit $got)"
    else echo "FAIL  measure with an --out $what: exit $got, want 2 and 'cannot write'"; cat "$d/out"; fails=$((fails + 1)); fi
  done
  # The default --out lands in cargo's target directory. Each case runs `measure` with no --out and a stub cargo (no build runs);
  # measure creates the file before it looks at GNU time, so the file's place is the observable.
  mkdir -p "$d/bin2"
  printf '%s\n' '#!/bin/sh' 'case "$1" in metadata) echo "{\"target_directory\":\"'"$d"'/tm\",\"workspace_root\":\"'"$d"'\"}" ;; esac' 'exit 0' > "$d/bin2/cargo"; chmod +x "$d/bin2/cargo"
  rm -rf "$d/t" "$d/tm"
  ( unset CARGO_TARGET_DIR; CARGO_TARGET_DIR=$d/t PATH="$d/bin2:$PATH" "$0" measure > "$d/out" 2>&1 )
  if [ -f "$d/t/test-target-memory.txt" ]; then echo "pass  default --out: CARGO_TARGET_DIR wins"
  else echo "FAIL  default --out with CARGO_TARGET_DIR=$d/t: no $d/t/test-target-memory.txt"; cat "$d/out"; fails=$((fails + 1)); fi
  ( unset CARGO_TARGET_DIR; PATH="$d/bin2:$PATH" "$0" measure > "$d/out" 2>&1 )
  if [ -f "$d/tm/test-target-memory.txt" ]; then echo "pass  default --out: cargo metadata's target_directory without CARGO_TARGET_DIR"
  else echo "FAIL  default --out from cargo metadata: no $d/tm/test-target-memory.txt"; cat "$d/out"; fails=$((fails + 1)); fi
  ( unset CARGO_TARGET_DIR; PATH="$d/bin:$PATH" "$0" measure > "$d/out" 2>&1 ); got=$?
  if [ "$got" = 2 ] && grep -q "no target directory" "$d/out"; then echo "pass  must fail: no target directory known (exit $got)"
  else echo "FAIL  no target directory: exit $got, want 2 and 'no target directory'"; cat "$d/out"; fails=$((fails + 1)); fi
  [ $fails = 0 ] && { echo "selftest: all cases pass"; return 0; }
  echo "selftest: $fails case(s) failed"; return 1
}

cmd=${1:-}; [ $# -gt 0 ] && shift
jobs=4; profile=dev; out=""; measured=""; ceilings=$CEILINGS_DEFAULT; overrides=()
while [ $# -gt 0 ]; do
  case "$1" in
    --jobs) jobs=${2:?}; shift 2 ;;
    --profile) profile=${2:?}; shift 2 ;;
    --out) out=${2:?}; shift 2 ;;
    --measured) measured=${2:?}; shift 2 ;;
    --ceilings) ceilings=${2:?}; shift 2 ;;
    --ceiling) overrides+=("${2:?}"); shift 2 ;;
    *) die "unknown argument $1" ;;
  esac
done
case "$cmd" in
  measure) [ -n "$out" ] || out=$(default_out) || exit 2; measure "$jobs" "$out" "$profile" ;;
  check) [ -n "$measured" ] || die "check needs --measured FILE"; check "$measured" "$ceilings" ${overrides[@]+"${overrides[@]}"} ;;
  run) [ -n "$out" ] || out=$(default_out) || exit 2; measure "$jobs" "$out" "$profile" || exit $?; check "$out" "$ceilings" ${overrides[@]+"${overrides[@]}"} ;;
  --selftest) selftest ;;
  *) sed -n '2,17p' "$0" | sed 's/^# \{0,1\}//'; exit 2 ;;
esac
