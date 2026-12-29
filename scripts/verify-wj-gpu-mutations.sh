#!/bin/sh
# Mutation checks for the wj_gpu runtime gates. Each mutant plants one bug in one file; the named test must then go
# red BY ITS OWN ASSERTION (not by a compile error), and the file is restored afterwards.
# Before planting, the same test is run unmutated and must be green and must have executed at least one test, so
# a gate that is red for any other reason, or runs nothing, cannot pass this script.
#   sh scripts/verify-wj-gpu-mutations.sh           every fake-level mutant, then a summary (exit 1 if any survives)
#   sh scripts/verify-wj-gpu-mutations.sh --real    every real-path mutant (needs an adapter: lavapipe in CI)
#   sh scripts/verify-wj-gpu-mutations.sh ID...     only the named mutants (CI runs one step per mutant)
#   sh scripts/verify-wj-gpu-mutations.sh --list    the mutant ids (fake-level, then real-path)
# Real-path mutants plant a bug in the device lifecycle of the wgpu backend. They build with the debug-only
# software-adapter-for-tests feature (a machine without a GPU uses lavapipe) and run with WJ_REQUIRE_GPU=1, so a
# missing adapter is a red baseline, never a green skip. `open-admits-software` and `info-ids` are killed only where the
# only adapter is a software one (the Linux lavapipe lane); on a machine with a GPU they survive by design.
#   sh scripts/verify-wj-gpu-mutations.sh --self-test   run g2 then g3 back to back; both must be reported "killed" (this
#                                                   catches a misread kill and a stale-binary restore) and every file restored
# Run from anywhere; it works in the repository root that holds it. Through the build slot on shared machines.
set -u
cd "$(dirname "$0")/.." || exit 2
. scripts/lib/test-count.sh
C=crates/wj-gpu-runtime
LOG=$(mktemp "${TMPDIR:-/tmp}/wj-gpu-mut.XXXXXX") || exit 2
bad=0
# restore FILE: put the original back AND give it a fresh mtime. mv alone keeps the backup's old mtime, which can be
# older than the mutant binary cargo already built, so cargo would not rebuild and the next run would test the
# previous mutant. Touching makes the restored file strictly newer than every build product.
restore() { mv "$1.mutbak" "$1" && touch "$1"; }
trap 'rm -f "$LOG"; for f in $C/src/*.rs $C/wj_gpu.wji; do [ -e "$f.mutbak" ] && restore "$f"; done' EXIT INT TERM

# REAL=1 while a real-path mutant runs (set by real_mutant).
REAL=0
run_tests() {
    if [ "$REAL" = 1 ]; then
        WJ_REQUIRE_GPU=1 cargo test -p wj_gpu --no-default-features --features software-adapter-for-tests --locked "$@" >"$LOG" 2>&1
    else
        cargo test -p wj_gpu --no-default-features --locked "$@" >"$LOG" 2>&1
    fi
}

# mutant ID FILE PERL-EXPRESSION EXPECT-TEST TEST-ARGS...
mutant() {
    id=$1; file=$2; expr=$3; expect=$4; shift 4
    if [ -n "$WANT" ] && ! echo " $WANT " | grep -q " $id "; then return; fi
    if ! run_tests "$@"; then
        echo "BASELINE RED  $id: the unmutated test already fails"; tail -20 "$LOG"; bad=$((bad + 1)); return
    fi
    if ! tc_require "$LOG" >/dev/null 2>&1; then
        echo "NOT RUN       $id: the unmutated filter ran 0 tests ($*)"; bad=$((bad + 1)); return
    fi
    cp "$file" "$file.mutbak" || exit 2
    perl -0pi -e "$expr" "$file"
    if cmp -s "$file" "$file.mutbak"; then
        echo "NOT APPLIED   $id: $file did not change"; restore "$file"; bad=$((bad + 1)); return
    fi
    if run_tests "$@"; then r=green; else r=red; fi
    restore "$file"
    if [ "$r" = green ]; then
        echo "SURVIVED      $id: $expect stayed green with the bug planted"; bad=$((bad + 1)); return
    fi
    if grep -qE 'could not compile|^error\[E[0-9]+\]' "$LOG"; then
        echo "COMPILE ERROR $id: red because the mutant does not compile, not because $expect failed"; bad=$((bad + 1)); return
    fi
    if ! grep -qE "^test .*$expect .*FAILED" "$LOG"; then
        echo "WRONG TEST    $id: red, but $expect is not among the failures"; bad=$((bad + 1)); return
    fi
    echo "killed        $id: $expect"
}

# real_mutant: as mutant, on the real backend (see the header).
real_mutant() { REAL=1; mutant "$@"; REAL=0; }

real_mutants() {
    # Colab job 43: Drop destroys the device without the lifecycle lock
    real_mutant lifecycle-drop $C/src/wgpu_backend.rs 's/(impl Drop for WgpuBackend \{\n    fn drop\(&mut self\) \{\n)        let _lifecycle = lifecycle_lock\(\);\n/$1/' \
        devices_are_created_and_destroyed_under_the_lifecycle_lock --test real_lifecycle
    # Colab job 43: open enumerates adapters and creates the device without the lifecycle lock
    real_mutant lifecycle-open $C/src/wgpu_backend.rs 's/(fn open_with\([^\n]*\{\n(?:        \/\/[^\n]*\n)*)        let _lifecycle = lifecycle_lock\(\);\n/$1/' \
        devices_are_created_and_destroyed_under_the_lifecycle_lock --test real_lifecycle
    # Colab job 42: every open creates its own instance
    real_mutant instance-per-open $C/src/wgpu_backend.rs 's/INSTANCE\.get_or_init\(new_instance\)\.clone\(\)/new_instance()/' \
        every_open_shares_one_instance --test real_lifecycle
    # Drop never destroys the queue and the device (ManuallyDrop leaks them)
    real_mutant device-leak $C/src/wgpu_backend.rs 's/\n\s*ManuallyDrop::drop\(&mut self\.queue\);\n\s*ManuallyDrop::drop\(&mut self\.device\);//' \
        eight_devices_dropped_at_once_are_all_destroyed --test real_lifecycle
    # G2 ids on a real stack: the wgpu backend drops the vendor id (killed where the adapter is lavapipe)
    real_mutant info-ids $C/src/wgpu_backend.rs 's/vendor_id: i\.vendor,/vendor_id: 0,/' \
        a_real_lavapipe_reports_mesas_ids_and_is_refused_by_its_type --test conformance a_real_lavapipe_reports_mesas_ids_and_is_refused_by_its_type
    # G4 on a real stack: the depth test always passes, so the far triangle drawn second overwrites the near one
    real_mutant depth-always $C/src/wgpu_backend.rs 's/depth_compare: Some\(wgpu::CompareFunction::Less\)/depth_compare: Some(wgpu::CompareFunction::Always)/' \
        real_only::draw_indexed_37x23_ids_and_depth_at_named_texels --test conformance draw_indexed_37x23_ids_and_depth_at_named_texels
    # G3 on a real stack: every dispatch runs one workgroup short of what was asked (the last 16 strand points stay unstepped)
    real_mutant dispatch-short $C/src/wgpu_backend.rs 's/cp\.dispatch_workgroups\(d\[0\], d\[1\], d\[2\]\)/cp.dispatch_workgroups(d[0].saturating_sub(1), d[1], d[2])/' \
        on_real::compute_golden_434k_strand_points --test conformance compute_golden_434k_strand_points
    # G4 on a real stack: readback returns the rows bottom to top, so ids and depth land on the mirrored texels
    real_mutant g4-ids $C/src/readback.rs 's/let start = row \* stride;/let start = (rows - 1 - row) * stride;/' \
        real_only::draw_indexed_37x23_ids_and_depth_at_named_texels --test conformance draw_indexed_37x23_ids_and_depth_at_named_texels
    # G2 on a real stack: Device::open takes the test switch (lane-only: needs a software-only machine)
    real_mutant open-admits-software $C/src/device.rs 's/Device::new\(Box::new\(crate::wgpu_backend::WgpuBackend::open\(\)\?\)\)/Device::with_backend(Box::new(crate::wgpu_backend::WgpuBackend::open_allowing_software()?))/' \
        open_refuses_what_only_the_test_switch_admits --test conformance
}

mutants() {
    # G2: the adapter policy accepts everything
    mutant g2 $C/src/adapter.rs 's/(pub fn check_adapter\(info: &AdapterInfo\) -> Result<\(\), String> \{)/$1\n    if true { return Ok(()); }/' \
        software_drivers_are_refused_by_name --test fake_g2_adapter_policy
    # G2 ids layer: the software id table is never consulted
    mutant software-ids $C/src/adapter.rs 's/SOFTWARE_IDS\.iter\(\)/SOFTWARE_IDS.iter().take(0)/' \
        software_ids_are_refused --test fake_g2_adapter_policy software_ids_are_refused
    # G3: an unknown spelling picks the first entry instead of an Err
    mutant g3 $C/src/formats.rs 's/Err\(format!\("unknown \{\} `\{\}`; accepted: \{\}", what, s, accepted\.join\(", "\)\)\)/Ok(table[0].1)/' \
        unknown_texture_format_lists_accepted --test fake_g3_validation
    # G4: readback returns the padded bytes
    mutant g4 $C/src/readback.rs 's/(pub fn strip_row_padding\([^{]*\{)/$1\n    if true { return Ok(img.data.clone()); }/' \
        width_65_rgba8_round_trips_tight --test fake_g4_readback_padding
    # G3 struct golden: the fake's strand step computes lane w as z - x instead of x - z
    mutant strand $C/src/fake.rs 's/\[y \+ z, x \* 2\.0, -w, x - z\]/[y + z, x * 2.0, -w, z - x]/' \
        on_fake::compute_golden_434k_strand_points --test conformance compute_golden_434k_strand_points
    # G6: the design doc's own mutation, a pub fn exposing a wgpu type from device.rs (compiles under both feature sets)
    mutant g6 $C/src/device.rs 's/\z/\n#[cfg(feature = "wgpu-backend")]\nimpl Device { pub fn raw(&self) -> &wgpu::Device { unimplemented!() } }\n/' \
        no_gpu_library_name_in_the_public_api_or_the_wji --test g6_boundary
    # G6 (backend file): a public accessor in wgpu_backend.rs
    mutant g6-backend $C/src/wgpu_backend.rs 's/\z/\nimpl WgpuBackend { pub fn raw(&self) -> &wgpu::Adapter { &self._adapter } }\n/' \
        no_gpu_library_name_in_the_public_api_or_the_wji --test g6_boundary
    # G6 (surface): a wgpu type on the .wji
    mutant g6-wji $C/wj_gpu.wji 's/(pub fn live_resources\(&self\) -> u64)/$1\n    pub fn raw(&self) -> wgpu::Device/' \
        no_gpu_library_name_in_the_public_api_or_the_wji --test g6_boundary
    # G6b: a test-only constructor on the .wji (the surface must match the crate's public API, test-only names excluded)
    mutant g6b $C/wj_gpu.wji 's/(pub fn live_resources\(&self\) -> u64)/$1\n    pub fn open_fake() -> Result<Device, string>/' \
        g6b_the_wji_matches_the_crate_type_for_type --test g6_boundary g6b_the_wji_matches_the_crate_type_for_type
    # G6b: a .wji parameter type drifts from the crate (u32 where the crate takes u64)
    mutant g6b-type $C/wj_gpu.wji 's/offset: u64, len: u64\)/offset: u64, len: u32)/' \
        g6b_the_wji_matches_the_crate_type_for_type --test g6_boundary g6b_the_wji_matches_the_crate_type_for_type
    # G6b: a public method in a second `impl Device` block (the gate once read only the first block)
    mutant g6b-impls $C/src/device.rs 's/\z/\nimpl Device {\n    pub fn unlisted(&self) -> u32 {\n        0\n    }\n}\n/' \
        g6b_the_wji_matches_the_crate_type_for_type --test g6_boundary g6b_the_wji_matches_the_crate_type_for_type
    # G6b: a `pub const fn` Device method (the gate once matched only the text `pub fn `)
    mutant g6b-qualified $C/src/device.rs 's/\n(impl Device \{\n)/\n$1    pub const fn unlisted(&self) -> u32 {\n        0\n    }\n/' \
        g6b_the_wji_matches_the_crate_type_for_type --test g6_boundary g6b_the_wji_matches_the_crate_type_for_type
    # G6b: a pub fn on the .wji outside `impl Device` (the gate once read only the first `impl Device` block there)
    mutant g6b-stray $C/wj_gpu.wji 's/\z/\npub fn stray() -> u32\n/' \
        g6b_the_wji_matches_the_crate_type_for_type --test g6_boundary g6b_the_wji_matches_the_crate_type_for_type
    # G6 (module): the backend module made public
    mutant g6-pubmod $C/src/lib.rs 's/\nmod wgpu_backend;/\npub mod wgpu_backend;/' \
        the_wgpu_backend_module_is_private --test g6_boundary
    # G11 stand-in: the iota program is off by one
    mutant g11 $C/src/fake.rs 's/&\(i as u32\)\.to_le_bytes\(\)/&((i + 1) as u32).to_le_bytes()/' \
        fake_iota_matches_the_cpu_reference --test fake_g11_stand_in
    # Lifetime: releasing does not bump the generation
    mutant lifetime $C/src/device.rs 's/slot\.generation = next;/let _ = next;/' \
        a_reused_slot_does_not_resurrect_the_old_handle --test lifetime
    # Handles: the device serial is not checked, so another device's handle resolves to this device's slot
    mutant cross-device $C/src/device.rs 's/if h\.device != self\.serial \{/if false {/' \
        a_handle_from_another_device_is_refused --test lifetime a_handle_from_another_device_is_refused
    # Handles: device serials wrap instead of running out, so two devices could share one
    mutant serial-wrap $C/src/device.rs 's/let next = current\s*\.checked_add\(1\)\s*\.ok_or_else\(\|\|\s*\{?\s*"device serials exhausted: this process has opened u32::MAX devices"\.to_string\(\)\s*\}?\)\?;/let next = current.wrapping_add(1);/' \
        device_serials_are_an_error_when_spent_never_a_wrap --lib device_serials_are_an_error_when_spent_never_a_wrap
    # Features: the fake reports f16 whatever it was built with
    mutant features $C/src/fake.rs 's/(fn features\(&self\) -> Features \{\n        )self\.features/$1Features { shader_f16: true, ..self.features }/' \
        a_fake_without_f16_reports_no_f16 --test fake_g3_validation a_fake_without_f16_reports_no_f16
    # Limits: a storage buffer past max_storage_binding_size is created
    mutant storage-binding $C/src/device.rs 's/&& size > self\.limits\.max_storage_binding_size \{/\&\& false {/' \
        storage_binding_size_is_enforced --test fake_g3_validation storage_binding_size_is_enforced
    # Limits: the per-axis workgroup size check is gone
    mutant workgroup-axis $C/src/device.rs 's/if x > mx \|\| y > my \|\| z > mz \{/if false {/' \
        workgroup_size_is_enforced_per_axis --test fake_g3_validation workgroup_size_is_enforced_per_axis
    # Limits: `@ workgroup_size` and `@/*c*/workgroup_size` are not read as the attribute (exact text only)
    mutant wgsl-attr-ws $C/src/wgsl_scan.rs 's/let name_at = skip_ws\(&src, i \+ p \+ 1\);/let name_at = i + p + 1;/' \
        workgroup_size_spelled_with_whitespace_or_comments_is_still_enforced --test fake_g3_validation workgroup_size_spelled_with_whitespace_or_comments_is_still_enforced
    # Limits: an unclosed `@workgroup_size(` reads as "no size" instead of an error
    mutant wgsl-unclosed $C/src/wgsl_scan.rs 's/let close = matching_paren\(&src, open\)\s*\.ok_or_else\(\|\| "\@workgroup_size has an unclosed `\(`"\.to_string\(\)\)\?;/let Some(close) = matching_paren(&src, open) else { return Ok(None) };/' \
        workgroup_size_spelled_with_whitespace_or_comments_is_still_enforced --test fake_g3_validation workgroup_size_spelled_with_whitespace_or_comments_is_still_enforced
    # Limits: a uniform buffer past max_uniform_binding_size is created
    mutant uniform-binding $C/src/device.rs 's/if kind == BufferKind::Uniform && size > self\.limits\.max_uniform_binding_size \{/if false {/' \
        uniform_binding_size_is_enforced --test fake_g3_validation uniform_binding_size_is_enforced
    # Limits: uniform buffers per stage are not counted
    mutant uniform-count $C/src/device.rs 's/if uniform > self\.limits\.max_uniform_buffers_per_stage \{/if uniform > u32::MAX - 1 {/' \
        uniform_buffers_per_stage_are_enforced --test fake_g3_validation uniform_buffers_per_stage_are_enforced
    # Limits: invocations per workgroup are not checked
    mutant invocations $C/src/device.rs 's/if invocations > self\.limits\.max_invocations_per_workgroup as u64 \{/if invocations > u64::MAX - 1 {/' \
        invocations_per_workgroup_are_enforced --test fake_g3_validation invocations_per_workgroup_are_enforced
    # Limits: bind group indices past max_bind_groups are accepted
    mutant bind-group $C/src/device.rs 's/if \*group >= self\.limits\.max_bind_groups \{/if false {/' \
        bind_group_index_is_enforced --test fake_g3_validation bind_group_index_is_enforced
    # Limits: storage buffers per stage are not counted
    mutant storage-count $C/src/device.rs 's/if storage > self\.limits\.max_storage_buffers_per_stage \{/if storage > u32::MAX - 1 {/' \
        storage_buffers_per_stage_are_enforced --test fake_g3_validation storage_buffers_per_stage_are_enforced
    # No panics: the device range check is gone (the fake alone would catch it; the permissive backend does not)
    mutant range $C/src/device.rs 's/if end > size \{/if false {/' \
        device_range_checks_do_not_depend_on_the_backend --test fake_g3_validation
    # No panics: offset + len wraps instead of failing
    mutant overflow $C/src/device.rs 's/\.checked_add\(len\)\s*\.ok_or_else\(\|\| format!\("\{\} of \{\} bytes at offset \{\} overflows u64", verb, len, offset\)\)\?;/.wrapping_add(len);/' \
        buffer_offset_plus_len_overflow_is_an_error --test fake_g3_validation
    # No panics: the row arithmetic multiplies without checking
    mutant rowmul $C/src/backend.rs 's/let tight = width\s*\.checked_mul\(bytes_per_texel\)\s*\.ok_or_else\(\|\| format!\("a row of \{\} texels of \{\} bytes overflows u32", width, bytes_per_texel\)\)\?;/let tight = width.wrapping_mul(bytes_per_texel);/' \
        row_arithmetic_overflow_is_an_error_not_a_panic --test fake_g4_readback_padding
    # No panics: the fake's dispatch thread count stops checking the third multiply
    mutant threads $C/src/fake.rs 's/\.and_then\(\|v\| v\.checked_mul\(d\[2\] as u64\)\)/.map(|v| v.wrapping_mul(d[2] as u64))/' \
        dispatch_thread_count_overflow_is_an_error --test fake_g3_validation
    # Handles: a slot at the last generation wraps instead of retiring
    mutant generation $C/src/device.rs 's/if let Some\(next\) = slot\.generation\.checked_add\(1\) \{/if let Some(next) = Some(slot.generation.wrapping_add(1)) {/' \
        a_slot_at_the_last_generation_is_retired_not_wrapped --lib
    # Fake: an unregistered (user) shader is accepted and mapped onto a registered built-in
    mutant swap $C/src/fake.rs 's/(\.find\(\|\(src, _\)\| src == wgsl\))/$1.or(self.registry.first())/' \
        a_user_shader_is_never_replaced_by_a_built_in --test fake_g3_validation
    # Fake: entry points match by substring
    mutant substring $C/src/fake.rs 's/\.find\(\|\(name, _\)\| name == entry\)/.find(|(name, _)| name.contains(entry))/' \
        entry_points_match_exactly_never_by_substring --test fake_g3_validation
    # Passes: a render pass with more (or fewer) color targets than its pipeline writes is submitted
    mutant pass-pipeline $C/src/device.rs 's/if desc\.colors\.len\(\) != want_colors\.len\(\) \{/if false {/' \
        a_render_pass_must_match_its_pipeline --test fake_g3_validation a_render_pass_must_match_its_pipeline
    # Limits: the bind-time storage binding size check is gone (the test lowers the limit to 1 KiB after create)
    mutant storage-limit $C/src/device.rs 's/if buf_kind == Some\(BufferKind::Storage\)\s*&& slot\.buf_size > self\.limits\.max_storage_binding_size\s*\{/if false {/' \
        a_storage_bind_over_the_binding_limit_is_an_error_before_submission --lib a_storage_bind_over_the_binding_limit_is_an_error_before_submission
    # Fake: a pass with several workgroup counts runs only the first
    mutant each-dispatch $C/src/fake.rs 's/for threads in threads \{/for threads in threads.into_iter().take(1) {/' \
        on_fake::every_dispatch_in_a_pass_runs --test conformance every_dispatch_in_a_pass_runs
}

if [ "${1:-}" = "--self-test" ]; then
    before=$(cat $C/src/*.rs $C/wj_gpu.wji | cksum)
    out=$(sh "$0" g2 g3 2>&1); rc=$?
    after=$(cat $C/src/*.rs $C/wj_gpu.wji | cksum)
    echo "$out"
    for id in g2 g3; do
        echo "$out" | grep -q "^killed  *$id:" || { echo "self-test FAILED: $id was not reported killed"; exit 1; }
    done
    [ "$rc" -eq 0 ] || { echo "self-test FAILED: exit $rc"; exit 1; }
    [ "$before" = "$after" ] || { echo "self-test FAILED: a mutated file was not restored"; exit 1; }
    echo "self-test ok: g2 and g3 killed back to back, files restored"
    exit 0
fi
IDS="g2 software-ids g3 strand g4 g6 g6-backend g6-wji g6b g6b-type g6b-impls g6b-qualified g6b-stray g6-pubmod g11 lifetime cross-device serial-wrap features storage-binding uniform-binding workgroup-axis wgsl-attr-ws wgsl-unclosed invocations bind-group storage-count uniform-count range overflow rowmul threads generation swap substring pass-pipeline storage-limit each-dispatch"
REAL_IDS="lifecycle-drop lifecycle-open instance-per-open device-leak info-ids depth-always dispatch-short g4-ids open-admits-software"
if [ "${1:-}" = "--list" ]; then echo "$IDS"; echo "$REAL_IDS"; exit 0; fi
if [ "${1:-}" = "--real" ]; then
    WANT="$REAL_IDS"
    real_mutants
else
    WANT="$*"
    for w in $WANT; do case " $IDS $REAL_IDS " in *" $w "*) ;; *) echo "unknown mutant id: $w (ids: $IDS $REAL_IDS)" >&2; exit 2 ;; esac; done
    mutants
    # Real-path mutants run only when named (they need an adapter); with no ids, WANT is empty and they are skipped.
    if [ -n "$WANT" ]; then real_mutants; fi
fi
if [ "$bad" -ne 0 ]; then echo "wj_gpu mutations: $bad problem(s)"; exit 1; fi
echo "wj_gpu mutations: every mutant killed"
