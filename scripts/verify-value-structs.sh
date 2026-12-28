#!/bin/sh
# verify-value-structs.sh: ADR-0031 "Value structs" (surface structs with fields cross as their fields).
# Run from anywhere: scripts/verify-value-structs.sh   (ONE slot2 invocation, one private cargo target; no build outside it)
#   Without slot2.sh (not on PATH, no WJ_SLOT2_BIN), or with WJ_VERIFY_NO_SLOT2=1 (a CI lane or a machine of its own),
#   the steps run directly in this checkout, after a printed note. `sh scripts/verify-value-structs.sh --inner` runs
#   them directly too: it is the call slot2 makes.
#   1. build and run the targeted tests: the crate_host, rust_surface and crate_struct_scope lib suites, the
#      int_inference_crate_surface_literals_test tests (real builds: crate widths by the file's imports) and the interpreter_rust_crates
#      integration target (value struct round trips, interpreted == compiled; the field-mismatch build error; opaque handles)
#   2. mutation check: each mutation must make a SPECIFIC test report "test result: FAILED" by assertion. The tree is
#      restored after each one.
#        valuestruct-order   encoder walks the fields in reverse -> the two-u32 round trip prints the wrong values
#        valuestruct-opaque  a field-less struct is taken as a value -> the opaque handle tests fail
#        surface-precedence  a lib.rs-discovered dependency keeps its key over the crate's surface (or_insert) -> the
#                            real-build literal width test reads `uint` formals and fails
#        bare-merge          two crates' different `Eight`s keep a bare entry -> the bare-table test fails
#        solver-imports      the solver's table ignores the file's imports -> the named-import table test fails
#        literal-scope       codegen takes a struct literal's fields by bare name -> a project homonym decides the
#                            crate struct's literal widths
#   0. before any build: every test name and lib filter below names a real test (`fn NAME` / a module file), so a
#      filter that matches nothing fails here by name instead of passing on "0 tests ran".
# On a CI lane (no slot2), commit each mutation on its own branch and run the same test names there (see the PR).
# Exit 0 only if 1 passes and every mutation is caught. Output ends with a one-line result.
set -u
ROOT=$(cd "$(dirname "$0")/.." && pwd)   # the repository root: this file lives in scripts/
if [ "${1:-}" != "--inner" ]; then
  SLOT2=${WJ_SLOT2_BIN:-}
  [ -n "$SLOT2" ] || SLOT2=$(command -v slot2.sh 2>/dev/null || true)
  if [ -n "${WJ_VERIFY_NO_SLOT2:-}" ]; then
    echo "verify-value-structs.sh: note: WJ_VERIFY_NO_SLOT2 is set; running the steps directly (cargo target: ${CARGO_TARGET_DIR:-target})" >&2
  elif [ -z "$SLOT2" ] || [ ! -x "$SLOT2" ]; then
    echo "verify-value-structs.sh: note: slot2.sh not found (WJ_SLOT2_BIN or PATH); running the steps directly (cargo target: ${CARGO_TARGET_DIR:-target})" >&2
  else
    export WJ_VERIFY_ROOT="$ROOT"
    exec "$SLOT2" run -k value-structs -- sh "$ROOT/scripts/verify-value-structs.sh" --inner
  fi
fi

. "$ROOT/scripts/lib/test-count.sh"
cd "${WJ_VERIFY_ROOT:-$ROOT}" || exit 2
T=$(mktemp -d "${TMPDIR:-/tmp}/value-structs.XXXXXX") || exit 2
W=src/interpreter/crate_host/wire.rs
S=src/package/rust_surface.rs
P=src/compiler/compilation_pipeline.rs
M=src/metadata/crate_metadata.rs
C=src/compiler/crate_struct_scope.rs
L=src/codegen/rust/struct_literal_scope.rs
FILES="$W $S $P $M $C $L"
git diff --quiet -- $FILES || { echo "refusing to run: uncommitted changes in $FILES (the mutation step restores with git checkout)"; exit 2; }
restore() { git checkout -q -- $FILES; }
trap 'restore; rm -rf "$T"' EXIT INT TERM

fail=0
step() { echo "=== $*"; }
LIB_TESTS="crate_host rust_surface crate_struct_scope struct_literal_scope"
IT=tests/int_inference_crate_surface_literals_test.rs
RC=tests/interpreter_rust_crates_test.rs

step "0. every filter names a real test"
for mod in $LIB_TESTS; do
  [ -n "$(find src -name "$mod.rs" -o -type d -name "$mod" | head -1)" ] || { echo "FAIL: lib filter '$mod' names no module"; fail=1; }
done
for pair in "$W a_value_struct_crosses_as_a_tuple_of_its_fields_in_declaration_order" \
  "$IT the_build_types_crate_call_and_struct_literals_from_the_surface" \
  "$IT the_build_takes_a_shared_struct_name_from_the_crate_the_file_imports_by_name" \
  "$IT the_bare_crate_struct_table_drops_a_name_two_crates_declare_differently" \
  "$IT a_project_struct_with_the_crates_name_does_not_capture_the_crates_literals" \
  "$IT a_glob_imported_crate_struct_is_not_taken_from_a_project_module_of_the_same_name" \
  "$RC a_two_u32_value_struct_crosses_in_declaration_order" \
  "$RC opaque_values_live_in_the_host_and_match_the_compiled_build" \
  "$C a_named_import_gives_the_bare_key_its_crate_in_either_order"; do
  set -- $pair
  grep -q "fn $2()" "$1" || { echo "FAIL: no test \`$2\` in $1 (the filter would match nothing)"; fail=1; }
done

step "1. build + targeted tests"
# A failing test is reported as a failure first: tc_require counts only "test result: ok" lines, so a red run would
# otherwise also read as "0 tests ran (the filter matched nothing)".
cargo test --release --lib -- $LIB_TESTS >"$T/lib.log" 2>&1; tail -5 "$T/lib.log"
! grep -q "test result: FAILED" "$T/lib.log" && tc_require "$T/lib.log" && grep -q "test result: ok" "$T/lib.log" || { echo "FAIL: lib tests"; fail=1; }
grep -q "a_value_struct_crosses_as_a_tuple_of_its_fields_in_declaration_order" "$T/lib.log" || { echo "FAIL: the value struct wire tests did not run"; fail=1; }
cargo test --release --test interpreter_rust_crates >"$T/it.log" 2>&1; tail -5 "$T/it.log"
! grep -q "test result: FAILED" "$T/it.log" && tc_require "$T/it.log" && grep -q "test result: ok" "$T/it.log" || { echo "FAIL: interpreter_rust_crates"; fail=1; }

cargo test --release --test all -- int_inference_crate_surface_literals_test:: >"$T/ii.log" 2>&1; tail -5 "$T/ii.log"
! grep -q "test result: FAILED" "$T/ii.log" && tc_require "$T/ii.log" && grep -q "test result: ok" "$T/ii.log" || { echo "FAIL: int_inference_crate_surface_literals_test"; fail=1; }
grep -q "the_build_types_crate_call_and_struct_literals_from_the_surface \.\.\. ok" "$T/ii.log" || { echo "FAIL: the real-build literal width test did not run"; fail=1; }
grep -q "the_build_takes_a_shared_struct_name_from_the_crate_the_file_imports_by_name \.\.\. ok" "$T/ii.log" || { echo "FAIL: the both-orders real-build test did not run"; fail=1; }
for name in a_project_struct_with_the_crates_name_does_not_capture_the_crates_literals a_glob_imported_crate_struct_is_not_taken_from_a_project_module_of_the_same_name; do
  grep -q "$name \.\.\. ok" "$T/ii.log" || { echo "FAIL: the homonym literal test $name did not pass"; fail=1; }
done

# mutate NAME FILE FROM TO TARGET-ARGS EXPECT   (EXPECT: a test name that must be among the failures)
mutate() {
  name=$1; file=$2; from=$3; to=$4; args=$5; expect=$6
  cp "$file" "$T/orig"
  perl -0pi -e 'BEGIN { $a = shift; $b = shift } s/\Q$a\E/$b/' "$from" "$to" "$file"
  if cmp -s "$file" "$T/orig"; then echo "FAIL: mutation '$name' did not apply (the source text moved)"; fail=1; return; fi
  # shellcheck disable=SC2086
  cargo test --release $args >"$T/m.log" 2>&1
  if grep -q "test result: FAILED" "$T/m.log" && grep -q "$expect \.\.\. FAILED" "$T/m.log"; then
    echo "caught:  $name  ($(grep -c '\.\.\. FAILED' "$T/m.log") failing tests)"
  else
    echo "FAIL: mutation '$name' SURVIVED (or only broke the build, or $expect did not fail); see $T/m.log"; tail -5 "$T/m.log"; fail=1
  fi
  cp "$T/orig" "$file"
}

step "2. mutation check"
mutate valuestruct-order $W 'fields.iter()
}' 'fields.iter().rev()
}' "--test interpreter_rust_crates" a_two_u32_value_struct_crosses_in_declaration_order
grep -q "assertion" "$T/m.log" || { echo "FAIL: valuestruct-order went red without an assertion (a decode error does not count)"; fail=1; }
mutate valuestruct-opaque $S '!decl.fields.is_empty()
}' 'true
}' "--test interpreter_rust_crates" opaque_values_live_in_the_host_and_match_the_compiled_build
mutate surface-precedence $P '            _ => {
                external_paths.insert(k, v);' '            _ => {
                external_paths.entry(k).or_insert(v);' "--test all -- int_inference_crate_surface_literals_test::" the_build_types_crate_call_and_struct_literals_from_the_surface
mutate bare-merge $M 'let agreed = decls.windows(2).all(|w| w[0] == w[1]);' 'let agreed = true;' "--test all -- int_inference_crate_surface_literals_test::" the_bare_crate_struct_table_drops_a_name_two_crates_declare_differently
mutate solver-imports $C '    if crates.is_empty() {
        return Vec::new();' '    if true {
        return Vec::new();' "--lib -- crate_struct_scope" a_named_import_gives_the_bare_key_its_crate_in_either_order
mutate literal-scope $L '        if name.contains("::") {
            return self.lookup_struct_field_types(name);' '        if true {
            return self.lookup_struct_field_types(name);' "--test all -- int_inference_crate_surface_literals_test::" a_project_struct_with_the_crates_name_does_not_capture_the_crates_literals

echo "=== result: $([ "$fail" -eq 0 ] && echo PASS || echo FAIL) (value-structs)"
[ "$fail" -eq 0 ]
