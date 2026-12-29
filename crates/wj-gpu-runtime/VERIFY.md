# wj_gpu runtime verify

Run on a build slot (slot2.sh, private target); never bare cargo.
Moved here from the ecosystem package `packages/wj-gpu` (owner decision 2026-12-05); also add
`crates/wj-gpu-runtime` to the allowed rust-interop crates list wherever it is gated.

## What these tests are, and which design gates are still open
The tests run on the fake backend (CPU memory, no GPU). Their names say so: `fake_g*` files check the shared `Device`
logic (validation, readback padding, handle bookkeeping) through the fake. They do NOT close the design gates of
`design/wj-gpu.md` section 6, which need a real adapter:

| Design gate | Status | What closes it |
|---|---|---|
| G2 adapter refusal | Real-stack check in place: `real_only::open_refuses_what_only_the_test_switch_admits` (Linux lane, lavapipe only: `Device::open` is `Err` naming llvmpipe) plus the policy unit tests in `fake_g2_adapter_policy`. Software is recognized by device type (cpu), then by vendor and device ids as the driver reports them (SwiftShader 0x1AE0/0xC0DE; WARP 0x1414/0x8C), then by name as a second layer. Mesa's vendor id 0x10005 is a Khronos-registered id, not a PCI id, and is not refused by ids: lavapipe reports 0x10005/0, and so does Honeykrisp, Apple Silicon hardware (`fake_g2_adapter_policy::honeykrisp_with_lavapipes_ids_is_admitted`); lavapipe is refused by its cpu type and its llvmpipe name. `real_only::a_real_lavapipe_reports_mesas_ids_and_is_refused_by_its_type` pins the ids wgpu reports for lavapipe and that the refusal is by type | closes once the lane step `wj-gpu-real-lavapipe` has run green on trunk |
| G3 compute golden | OPEN until a hardware run. The design's case is in place: `conformance::on_real::compute_golden_434k_strand_points` steps 434,000 `StrandPoint { pos: vec4<f32> }` structs over 6,782 workgroups in place and requires `read_buffer` bit-equal (compared as bit patterns) to a CPU reference. Each lane is one correctly rounded f32 operation with no product feeding a sum (nothing a driver may fuse into an FMA) and every input is normal, so the result is exact on any conforming adapter. Green on lavapipe; the u32 scalar case `compute_golden_434k` stays (green on the M5 Metal run of #96). Mutants `strand` (fake) and `dispatch-short` (real). Validation and no-panic checks run in `fake_g3_validation` | the strand-point case green on a hardware GPU (`WJ_REQUIRE_GPU=1`, command 6) |
| G4 render golden | OPEN until a hardware run. The design's case is in place: `conformance::real_only::draw_indexed_37x23_ids_and_depth_at_named_texels` makes one `draw_indexed` of two triangles with distinct ids and depths (near id 22 at 0.25 first, far id 11 at 0.75 second) into 37x23 rgba32float + r32uint + depth32float and checks the exact id, depth bits and color at seven named texels: far only, near only, near over far (only the depth test keeps it), and two left at the clear. Two of them, (12, 2) and (12, 20), mirror each other across the middle row and hold different ids, so rows read back in the wrong order fail. Every named texel center is at least 2 texels from every edge. Green on lavapipe; mutants `depth-always` and `g4-ids` (real). `draw_indexed_37x23_into_three_targets` (one triangle, every texel equal; green on the M5 Metal run of #96) still checks every texel and the row-padding strip, which also runs in `fake_g4_readback_padding`. The fake does not rasterize, so the golden is real-only | `draw_indexed` into 37x23 r32uint + rgba32float + depth32float on a real GPU, exact IDs and depth at known pixels |
| G5 precise math | OPEN, not started | the Metal probe and patch |
| G6 no leak | CLOSED here: `g6_boundary` scans the whole public surface and the `.wji`, with self-tests and mutants | n/a |
| G6b surface matches | CLOSED here: `g6_boundary::g6b_the_wji_matches_the_crate_type_for_type` checks the hand-written `wj_gpu.wji` against `impl Device` and the public structs (see below), with self-tests and mutants `g6b`, `g6b-type`, `g6b-impls`, `g6b-qualified`, `g6b-stray` | n/a |
| G11 equivalence | OPEN (`fake_g11_stand_in` is a stand-in: the fake computes its own golden) | each golden runs interpreted and compiled with equal outputs (ADR-0022) |

The wgpu path (`src/wgpu_backend.rs`) implements every `Backend` operation: buffers (aligned and read-modify-write
writes), textures, padded readback, shaders, compute and render pipelines, pass submission, release, `limits()` (8 limits,
each enforced by `Device` whatever the backend) and `features()` (shader-f16, shader-f64, timestamp query, and
`precise_math`, which the wgpu path reports false because it does not yet compile without fast math). Each operation runs inside wgpu error scopes; device loss and
validation errors become `Err` strings, never panics. `tests/conformance.rs` runs one set of cases against the fake
(`on_fake::*`) and against the real adapter (`on_real::*`, plus `real_only::*`). With `WJ_REQUIRE_GPU=1` a missing
adapter FAILS those tests; without it they print SKIP. Real-adapter results are recorded in the PR that wired the path.
Handle lifetime (`lifetime.rs`, plus the unit tests in `src/device.rs`) tests real `Device` code and is not fake-specific.
A `Handle` is a value `{device, index, generation}`. `device` is the serial of the `Device` that made it, taken from a
process-wide counter that is an `Err` when spent (never a wrap), so a handle from another device, or a forged one, is an `Err`
("belongs to another device"), never another device's resource.

Limits enforced by `Device` (the backend's own limits, so the fake and wgpu agree): buffer size, storage and uniform binding
size (at create, and again at bind, under the limits the pass is submitted with), texture dimension, workgroups per dimension (at dispatch), workgroup size
per axis and invocations per workgroup (at `create_compute_pipeline`, read from the entry point's `@workgroup_size`: integer
literals or module-scope `const`s with a literal value, whitespace and comments allowed inside the attribute; an
`override`-sized workgroup or an unclosed attribute is an `Err`, not a pass), bind group index, and storage and uniform buffers
per stage (counted per pass, which is conservative: a pass's compute stage is its only stage).

Passes are described by value structs (`DispatchDesc`, `RenderPassDesc`, built from `Bind`, `ColorTarget`, `DepthTarget` and
`Draw`) and return a `PassTiming` (`wall_ns` always; `gpu_ns` is `None` until timestamp queries are wired). A dispatch runs
each entry of `groups` in order in one pass; an empty `groups` or a zero count is an `Err`. `Device` checks a render pass
against the pipeline it names before anything is submitted: the color target count, each target's format and render-target
flag, the 4-value clears, equal sizes across attachments, and the depth target (present exactly when the pipeline has a depth
format, of that format). `create_render_pipeline` takes a `RenderPipelineDesc`: one vertex format name per attribute, color
formats that are not depth formats, and an optional depth format. Samplers are handles (`create_sampler(filter, address)`) and
bind like buffers and textures; a released sampler in a pass is an `Err`.

`real_only::profile_dump` writes the adapter's info, limits and features as JSON to `$WJ_GPU_PROFILE_OUT`, else
`$CARGO_TARGET_TMPDIR/wj_gpu_profile.json`, and prints it.

G6b (`wj_gpu.wji` against the crate): the `.wji` is hand-written. For each method in its `impl Device` blocks the crate must
have a public `Device` method (read from every `impl Device` block in every file under `src/`, with any of `const`, `async`,
`unsafe`, `extern` before `fn`) of that name with the same receiver, parameter names and types, and return type, Rust types read
under the surface mapping (`&str` and `String` are `string`, `&[T]` is `&Vec<T>`, lifetimes dropped). Each struct with fields
must have exactly those public fields in the crate, type for type, and no private one; a struct written `{}` must have no
public field; an enum or type alias on the `.wji` must be one of the crate. No `pub fn` may stand outside `impl Device` on the
`.wji`. Every crate struct, enum or type alias a signature names must be declared on the `.wji`; no test-only name (`FakeBackend`,
`open_fake`, `open_allowing_software`, `lifecycle_counters`, `new`, `Backend`, ...) may appear. Every public `Device` method
must be on the `.wji` or test-only. G6b does NOT check: doc comments, behavior, the crate's free functions or methods of
types other than `Device`, generic or `where` clauses, or that the `.wji` is byte-equal to what `wj rust-surface` would
generate (the generator collects only free `fn` items and `pub use`, not methods or struct fields).

## Commands
1. `cargo test -p wj_gpu --no-default-features --locked` : fake-level tests plus G6 and lifetime. Test binaries: lib (unit),
   fake_g2_adapter_policy, fake_g3_validation, fake_g4_readback_padding, g6_boundary, fake_g11_stand_in, lifetime.
   CI step `wj-gpu-runtime-tests` (`scripts/ci/jobs/gpu.steps`); it needs no GPU.
2. `cargo build -p wj_gpu --locked` : default features, compiles `wgpu_backend.rs` against wgpu 29.0.4.
3. `cargo clippy -p wj_gpu --all-targets --locked -- -D warnings` : default features, zero warnings. Repeat with `--no-default-features`.
4. `sh scripts/verify-wj-gpu-runtime.sh` runs commands 2 and 3 as one gate (CI step `wj-gpu-runtime`);
   `sh scripts/verify-wj-gpu-runtime.sh --self-test` first requires the unplanted gate green, then plants
   `InstanceDescriptor::default()` and requires red on that call (step `wj-gpu-runtime-selftest`).
5. `sh scripts/verify-wj-gpu-mutations.sh` plants every mutant below and requires each named test to go red by its own
   assertion (a compile error does not count), after first requiring the unmutated test green with at least one test run.
   CI runs one step per mutant (`wj-gpu-mutant-<id>`, `sh scripts/verify-wj-gpu-mutations.sh <id>`). `--list` prints the ids.
6. `WJ_REQUIRE_GPU=1 cargo test -p wj_gpu --locked --test conformance --test real_lifecycle` : real-adapter conformance and the
   device lifecycle (needs a GPU outside a sandbox that hides Metal).
7. GPU-less machines: `WJ_REQUIRE_GPU=1 cargo test -p wj_gpu --locked --features software-adapter-for-tests --test conformance --test real_lifecycle`
   (debug only; `--release` with the feature is a compile error). The test switch `Device::open_allowing_software` takes the
   software adapter (lavapipe, `apt install mesa-vulkan-drivers`) when there is no hardware one, so the whole wgpu path runs.
   Linux CI lane steps `lavapipe` and `wj-gpu-real-lavapipe` (`scripts/ci/jobs/gpu.steps`).
8. `sh scripts/verify-wj-gpu-mutations.sh --real` : the real-path mutants below, built as in command 7. One lane step each
   (`wj-gpu-mutant-<id>`).
Commands 2 and 3 are required because the fake-backend tests never compile the wgpu path. `Cargo.lock` is committed and `--locked` enforces it.

## Mutants (each must turn its named test red; the script restores the file)
| id | planted bug | test that goes red |
|---|---|---|
| g2 | `check_adapter` returns `Ok(())` first | `fake_g2_adapter_policy::software_drivers_are_refused_by_name` |
| software-ids | the software id table is never consulted | `fake_g2_adapter_policy::software_ids_are_refused` |
| g3 | `parse_enum` returns the first entry instead of `Err` | `fake_g3_validation::unknown_texture_format_lists_accepted` |
| strand | the fake's strand step computes lane w as `z - x` | `conformance::on_fake::compute_golden_434k_strand_points` |
| g4 | `strip_row_padding` returns the padded bytes | `fake_g4_readback_padding::width_65_rgba8_round_trips_tight` |
| g6 | `#[cfg(feature = "wgpu-backend")] pub fn raw(&self) -> &wgpu::Device` in `device.rs` (compiles under both feature sets) | `g6_boundary::no_gpu_library_name_in_the_public_api_or_the_wji` |
| g6-backend | a public accessor returning a wgpu type in `wgpu_backend.rs` | same |
| g6-wji | a wgpu type on the `.wji` | same |
| g6b | `pub fn open_fake() -> Result<Device, string>` planted on the `.wji` | `g6_boundary::g6b_the_wji_matches_the_crate_type_for_type` |
| g6b-type | `read_buffer`'s `len` is `u32` on the `.wji` (the crate takes `u64`) | same |
| g6b-impls | an unlisted public method in a second `impl Device` block in `device.rs` | same |
| g6b-qualified | an unlisted `pub const fn` method in `impl Device` | same |
| g6b-stray | `pub fn stray() -> u32` on the `.wji` outside `impl Device` | same |
| g6-pubmod | `wgpu_backend` made a public module | `g6_boundary::the_wgpu_backend_module_is_private` |
| g11 | the iota program is off by one | `fake_g11_stand_in::fake_iota_matches_the_cpu_reference` |
| lifetime | release does not bump the generation | `lifetime::a_reused_slot_does_not_resurrect_the_old_handle` |
| cross-device | `Device` skips the handle's device serial check | `lifetime::a_handle_from_another_device_is_refused` |
| serial-wrap | device serials wrap instead of running out | `device::tests::device_serials_are_an_error_when_spent_never_a_wrap` |
| features | the fake reports f16 whatever it was built with | `fake_g3_validation::a_fake_without_f16_reports_no_f16` |
| storage-binding | a storage buffer past `max_storage_binding_size` is created | `fake_g3_validation::storage_binding_size_is_enforced` |
| uniform-binding | a uniform buffer past `max_uniform_binding_size` is created | `fake_g3_validation::uniform_binding_size_is_enforced` |
| workgroup-axis | the per-axis workgroup size check is gone | `fake_g3_validation::workgroup_size_is_enforced_per_axis` |
| wgsl-attr-ws | `@ workgroup_size` and `@/*c*/workgroup_size` are not read as the attribute | `fake_g3_validation::workgroup_size_spelled_with_whitespace_or_comments_is_still_enforced` |
| wgsl-unclosed | an unclosed `@workgroup_size(` reads as "no size" | same |
| invocations | invocations per workgroup are not checked | `fake_g3_validation::invocations_per_workgroup_are_enforced` |
| bind-group | bind group indices past `max_bind_groups` are accepted | `fake_g3_validation::bind_group_index_is_enforced` |
| storage-count | storage buffers per stage are not counted | `fake_g3_validation::storage_buffers_per_stage_are_enforced` |
| uniform-count | uniform buffers per stage are not counted | `fake_g3_validation::uniform_buffers_per_stage_are_enforced` |
| range | `Device` drops its buffer range check | `fake_g3_validation::device_range_checks_do_not_depend_on_the_backend` |
| overflow | `offset + len` wraps | `fake_g3_validation::buffer_offset_plus_len_overflow_is_an_error` |
| rowmul | row bytes multiply without a check | `fake_g4_readback_padding::row_arithmetic_overflow_is_an_error_not_a_panic` |
| threads | the fake's dispatch thread count stops checking its third multiply | `fake_g3_validation::dispatch_thread_count_overflow_is_an_error` |
| generation | a slot at the last generation wraps instead of retiring | `device::tests::a_slot_at_the_last_generation_is_retired_not_wrapped` |
| swap | an unregistered shader maps onto a registered built-in | `fake_g3_validation::a_user_shader_is_never_replaced_by_a_built_in` |
| substring | entry points match by substring | `fake_g3_validation::entry_points_match_exactly_never_by_substring` |
| pass-pipeline | a render pass with a different color target count than its pipeline is submitted | `fake_g3_validation::a_render_pass_must_match_its_pipeline` |
| storage-limit | the bind-time storage binding size check is gone (the test lowers the limit to 1 KiB after create) | `device::tests::a_storage_bind_over_the_binding_limit_is_an_error_before_submission` (`--lib`) |
| each-dispatch | the fake runs only the first workgroup count of a pass | `conformance::on_fake::every_dispatch_in_a_pass_runs` |

Real-path mutants (`--real`; an adapter is required, lavapipe on the Linux lane). The lifecycle ones are read through debug-only
counters in `wgpu_backend.rs` (`Device::lifecycle_counters`: instances created, devices created and destroyed, and
lifecycle entries made without the lock), so they fail on any driver, not only the NVIDIA one whose races motivated the fixes.

| id | planted bug | test that goes red |
|---|---|---|
| lifecycle-drop | `Drop for WgpuBackend` does not take the lifecycle lock (Colab job 43) | `real_lifecycle::devices_are_created_and_destroyed_under_the_lifecycle_lock` |
| lifecycle-open | `open` does not take the lifecycle lock (job 43) | same |
| instance-per-open | each open creates its own instance (job 42) | `real_lifecycle::every_open_shares_one_instance` |
| device-leak | Drop never runs `ManuallyDrop::drop` on the queue and device | `real_lifecycle::eight_devices_dropped_at_once_are_all_destroyed` |
| info-ids | the wgpu backend reports `vendor_id` 0 | `conformance::real_only::a_real_lavapipe_reports_mesas_ids_and_is_refused_by_its_type` (killed only where the adapter is lavapipe) |
| depth-always | the depth test always passes in `wgpu_backend.rs` | `conformance::real_only::draw_indexed_37x23_ids_and_depth_at_named_texels` |
| dispatch-short | every dispatch runs one workgroup short in `wgpu_backend.rs` | `conformance::on_real::compute_golden_434k_strand_points` |
| g4-ids | readback returns the rows bottom to top | `conformance::real_only::draw_indexed_37x23_ids_and_depth_at_named_texels` |
| open-admits-software | `Device::open` takes the test switch | `conformance::real_only::open_refuses_what_only_the_test_switch_admits` (killed only where the only adapter is software) |

## Not done (tracked)
- The fake runs only registered programs (`FakeBackend::with_shader`); render passes only apply clears. It is test-only and is not on the `.wji`.
- `Device::open(precise_math)` of the design and the carried naga FMA patch (naga 29.0.4 comes from crates.io with no `[patch]`).
  The test-adapter switch (owner 2026-12-07) is in: feature `software-adapter-for-tests`, a compile error outside debug builds.
- `PassTiming::gpu_ns` is always `None`: timestamp queries are not wired yet.
- An automated test that opens a real hardware adapter (needs a hardware GPU lane; the Linux lane is lavapipe).
- `wj_gpu.wji` is a draft: the `&Handle` versus by-value question is unreconciled.
