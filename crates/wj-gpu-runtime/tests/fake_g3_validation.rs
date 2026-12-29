//! Fake-level G3: bad input is an `Err` that says what is accepted, and nothing panics. The design gate G3
//! (a compute golden over 434k structs, bit-equal to a CPU reference, on a real GPU) is still OPEN; see VERIFY.md.
mod common;
use common::*;
use wj_gpu::backend::*;
use wj_gpu::{Device, FakeBackend, FakeEntry, RenderPipelineDesc};

#[test]
fn unknown_texture_format_lists_accepted() {
    let mut d = device();
    let err = d.create_texture(4, 4, 1, "rgba9", false).unwrap_err();
    assert!(err.contains("unknown texture format `rgba9`"), "{}", err);
    assert!(err.contains("rgba8unorm") && err.contains("depth32float"), "{}", err);
}

#[test]
fn unknown_buffer_kind_lists_accepted() {
    let mut d = device();
    let err = d.create_buffer("blob", 16).unwrap_err();
    assert!(err.contains("storage, uniform, index, vertex"), "{}", err);
}

#[test]
fn zero_sized_resources_are_errors() {
    let mut d = device();
    assert!(d.create_buffer("storage", 0).is_err());
    assert!(d.create_texture(0, 4, 1, "rgba8unorm", false).is_err());
    assert!(d.create_texture(4, 4, 0, "rgba8unorm", false).is_err());
}

#[test]
fn buffer_write_and_read_overrun_are_errors() {
    let mut d = device();
    let b = d.create_buffer("storage", 8).unwrap();
    assert!(d.write_buffer(b, 4, &[0u8; 8]).unwrap_err().contains("overruns"));
    assert!(d.read_buffer(b, 0, 9).unwrap_err().contains("overruns"));
    assert!(d.write_buffer(b, 0, &[1u8; 8]).is_ok());
}

#[test]
fn texture_write_must_match_the_mip_size() {
    let mut d = device();
    let t = d.create_texture(4, 4, 2, "rgba8unorm", false).unwrap();
    assert!(d.write_texture(t, 0, &[0u8; 10]).is_err());
    assert!(d.write_texture(t, 0, &[0u8; 64]).is_ok());
    assert!(d.write_texture(t, 1, &[0u8; 16]).is_ok());
    assert!(d.write_texture(t, 2, &[0u8; 4]).unwrap_err().contains("out of range"));
}

#[test]
fn bad_pipeline_strings_are_errors() {
    let mut d = device();
    let s = d.create_shader(RENDER_WGSL).unwrap();
    let e = d
        .create_render_pipeline(&RenderPipelineDesc {
            vertex_layout: strings(&["float32x9"]),
            ..render_pipeline(s, "vs_main", "fs_main")
        })
        .unwrap_err();
    assert!(e.contains("unknown vertex format"), "{}", e);
    let e = d
        .create_render_pipeline(&RenderPipelineDesc {
            topology: "blobs".to_string(),
            ..render_pipeline(s, "vs_main", "fs_main")
        })
        .unwrap_err();
    assert!(e.contains("accepted: triangle-list"), "{}", e);
    let e = d
        .create_render_pipeline(&RenderPipelineDesc {
            depth: Some("rgba8unorm".to_string()),
            ..render_pipeline(s, "vs_main", "fs_main")
        })
        .unwrap_err();
    assert!(e.contains("not a depth format"), "{}", e);
    let e = d
        .create_render_pipeline(&render_pipeline(s, "vs_missing", "fs_main"))
        .unwrap_err();
    assert!(e.contains("vs_missing"), "{}", e);
}

#[test]
fn empty_shader_and_missing_entry_are_errors() {
    let mut d = device();
    assert!(d.create_shader("  ").is_err());
    let s = d.create_shader(COMPUTE_WGSL).unwrap();
    assert!(d.create_compute_pipeline(s, "nope").unwrap_err().contains("nope"));
}

#[test]
fn zero_workgroups_and_wrong_handle_kind_are_errors() {
    let mut d = device();
    let s = d.create_shader(COMPUTE_WGSL).unwrap();
    let p = d.create_compute_pipeline(s, "iota_u32").unwrap();
    let b = d.create_buffer("storage", 16).unwrap();
    assert!(d.dispatch(&compute(p, &[(0, 0, b)], (0, 1, 1))).is_err());
    // a buffer is not a pipeline
    assert!(d
        .dispatch(&compute(b, &[(0, 0, b)], (1, 1, 1)))
        .unwrap_err()
        .contains("expected"));
}

#[test]
fn render_targets_are_checked() {
    let mut d = device();
    let s = d.create_shader(RENDER_WGSL).unwrap();
    let p = d
        .create_render_pipeline(&render_pipeline(s, "vs_main", "fs_main"))
        .unwrap();
    let plain = d.create_texture(4, 4, 1, "rgba8unorm", false).unwrap();
    let spec = render_pass(p, &[plain], [0.0; 4], None, &[]);
    assert!(d.render(&spec).unwrap_err().contains("render target"));
}

#[test]
fn a_render_pass_must_match_its_pipeline() {
    let mut d = device();
    let s = d.create_shader(RENDER_WGSL).unwrap();
    let p = d
        .create_render_pipeline(&render_pipeline(s, "vs_main", "fs_main"))
        .unwrap();
    let (c0, c1) = (
        d.create_texture(4, 4, 1, "rgba8unorm", true).unwrap(),
        d.create_texture(4, 4, 1, "rgba8unorm", true).unwrap(),
    );
    let e = d
        .render(&render_pass(p, &[c0, c1], [0.0; 4], None, &[]))
        .unwrap_err();
    assert!(
        e.contains("2 color targets") && e.contains("built for 1"),
        "{}",
        e
    );
    let e = d
        .render(&render_pass(p, &[], [0.0; 4], None, &[]))
        .unwrap_err();
    assert!(e.contains("0 color targets"), "{}", e);
    let wrong = d.create_texture(4, 4, 1, "r32uint", true).unwrap();
    let e = d
        .render(&render_pass(p, &[wrong], [0.0; 4], None, &[]))
        .unwrap_err();
    assert!(e.contains("R32Uint") && e.contains("Rgba8Unorm"), "{}", e);
    let z = d.create_texture(4, 4, 1, "depth32float", true).unwrap();
    let e = d
        .render(&render_pass(p, &[c0], [0.0; 4], Some((z, 1.0)), &[]))
        .unwrap_err();
    assert!(e.contains("no depth format"), "{}", e);
    let small = d.create_texture(2, 2, 1, "rgba8unorm", true).unwrap();
    let mut two = render_pass(p, &[c0], [0.0; 4], None, &[]);
    two.colors[0].clear = vec![0.0; 3];
    let e = d.render(&two).unwrap_err();
    assert!(e.contains("needs 4"), "{}", e);
    d.render(&render_pass(p, &[c0], [0.0; 4], None, &[]))
        .unwrap();
    d.render(&render_pass(p, &[small], [0.0; 4], None, &[]))
        .unwrap();

    let pd = d
        .create_render_pipeline(&RenderPipelineDesc {
            depth: Some("depth32float".to_string()),
            ..render_pipeline(s, "vs_main", "fs_main")
        })
        .unwrap();
    let e = d
        .render(&render_pass(pd, &[c0], [0.0; 4], None, &[]))
        .unwrap_err();
    assert!(e.contains("needs a Depth32Float depth target"), "{}", e);
    let e = d
        .render(&render_pass(pd, &[small], [0.0; 4], Some((z, 1.0)), &[]))
        .unwrap_err();
    assert!(
        e.contains("depth target is 4x4") && e.contains("2x2"),
        "{}",
        e
    );
    d.render(&render_pass(pd, &[c0], [0.0; 4], Some((z, 1.0)), &[]))
        .unwrap();
}

#[test]
fn pipeline_formats_are_checked_by_role() {
    let mut d = device();
    let s = d.create_shader(RENDER_WGSL).unwrap();
    let e = d
        .create_render_pipeline(&RenderPipelineDesc {
            colors: strings(&["depth32float"]),
            ..render_pipeline(s, "vs_main", "fs_main")
        })
        .unwrap_err();
    assert!(e.contains("not a color format"), "{}", e);
    let e = d
        .create_render_pipeline(&RenderPipelineDesc {
            colors: strings(&[""]),
            ..render_pipeline(s, "vs_main", "fs_main")
        })
        .unwrap_err();
    assert!(e.contains("format"), "{}", e);
    let e = d
        .create_render_pipeline(&RenderPipelineDesc {
            vertex_layout: Vec::new(),
            ..render_pipeline(s, "vs_main", "fs_main")
        })
        .unwrap_err();
    assert!(e.contains("vertex layout is empty"), "{}", e);
    // One name per entry: the old comma-joined spelling is not accepted.
    let e = d
        .create_render_pipeline(&RenderPipelineDesc {
            vertex_layout: strings(&["float32x3,float32x2"]),
            ..render_pipeline(s, "vs_main", "fs_main")
        })
        .unwrap_err();
    assert!(e.contains("vertex format"), "{}", e);
}

#[test]
fn samplers_are_handles_and_a_released_one_does_not_bind() {
    let mut d = device();
    let before = d.live_resources();
    assert!(d
        .create_sampler("cubic", "repeat")
        .unwrap_err()
        .contains("filter"));
    assert!(d
        .create_sampler("linear", "wrap")
        .unwrap_err()
        .contains("address"));
    let sm = d.create_sampler("linear", "clamp-to-edge").unwrap();
    assert_eq!(d.live_resources(), before + 1);
    let s = d.create_shader(COMPUTE_WGSL).unwrap();
    let p = d.create_compute_pipeline(s, "iota_u32").unwrap();
    let b = d.create_buffer("storage", 16).unwrap();
    d.release(sm).unwrap();
    assert_eq!(
        d.live_resources(),
        before + 3,
        "the sampler is freed: shader, pipeline and buffer remain"
    );
    let e = d
        .dispatch(&compute(p, &[(0, 0, b), (0, 1, sm)], (1, 1, 1)))
        .unwrap_err();
    assert!(e.contains("released"), "{}", e);
    // A sampler is not a buffer.
    let sm = d.create_sampler("nearest", "repeat").unwrap();
    assert!(d.read_buffer(sm, 0, 4).unwrap_err().contains("expected"));
}

#[test]
fn a_dispatch_needs_groups_and_runs_each_in_order() {
    let mut d = device();
    let s = d.create_shader(COMPUTE_WGSL).unwrap();
    let p = d.create_compute_pipeline(s, "double_u32").unwrap();
    let b = d.create_buffer("storage", 16).unwrap();
    d.write_buffer(b, 0, &[1, 0, 0, 0, 2, 0, 0, 0, 3, 0, 0, 0, 4, 0, 0, 0])
        .unwrap();
    let mut desc = compute(p, &[(0, 0, b)], (1, 1, 1));
    desc.groups.clear();
    assert!(d.dispatch(&desc).unwrap_err().contains("at least one"));
    desc.groups = vec![(1, 1, 1), (1, 1, 1), (1, 1, 1)];
    desc.timed = true;
    let t = d.dispatch(&desc).unwrap();
    assert_eq!(t.gpu_ns, None, "no GPU timestamps yet");
    assert_eq!(
        u32s(&d.read_buffer(b, 0, 16).unwrap()),
        vec![8, 16, 24, 32],
        "three dispatches, three doublings"
    );
    desc.groups = vec![(1, 1, 1), (0, 1, 1)];
    assert!(d.dispatch(&desc).unwrap_err().contains("greater than zero"));
    assert_eq!(
        u32s(&d.read_buffer(b, 0, 16).unwrap()),
        vec![8, 16, 24, 32],
        "a refused pass runs nothing"
    );
}

// ---- Caller input never panics: every overflow and out-of-range case is a typed Err -------------------------

/// A device over a backend that checks nothing, so an `Err` here comes from `Device` itself.
fn permissive() -> Device {
    Device::new(Box::new(Permissive::new())).unwrap()
}

#[test]
fn buffer_offset_plus_len_overflow_is_an_error() {
    for mut d in [device(), permissive()] {
        let b = d.create_buffer("storage", 8).unwrap();
        let e = d.write_buffer(b, u64::MAX, &[0u8; 2]).unwrap_err();
        assert!(e.contains("overflows"), "{}", e);
        let e = d.read_buffer(b, u64::MAX, 2).unwrap_err();
        assert!(e.contains("overflows"), "{}", e);
        let e = d.read_buffer(b, 1, u64::MAX).unwrap_err();
        assert!(e.contains("overflows"), "{}", e);
    }
}

#[test]
fn device_range_checks_do_not_depend_on_the_backend() {
    let mut d = permissive();
    let b = d.create_buffer("storage", 8).unwrap();
    assert!(d.write_buffer(b, 4, &[0u8; 8]).unwrap_err().contains("overruns"));
    assert!(d.read_buffer(b, 0, 9).unwrap_err().contains("overruns"));
    assert!(d.read_buffer(b, 8, 1).unwrap_err().contains("overruns"));
    // in range reaches the backend, and an empty range at the end is fine
    assert!(d.write_buffer(b, 0, &[0u8; 8]).is_ok());
    assert!(d.read_buffer(b, 8, 0).is_ok());
}

#[test]
fn oversized_buffers_are_errors_not_allocations() {
    for mut d in [device(), permissive()] {
        let e = d.create_buffer("storage", u64::MAX).unwrap_err();
        assert!(e.contains("exceeds"), "{}", e);
        let e = d.create_buffer("storage", Limits::WEBGPU_DEFAULT.max_buffer_size + 1).unwrap_err();
        assert!(e.contains("exceeds"), "{}", e);
    }
    // the fake enforces its limit even when called directly, without Device in front of it
    let mut f = fake();
    assert!(f.create_buffer(BufferKind::Storage, u64::MAX).unwrap_err().contains("exceeds"));
}

#[test]
fn texture_size_overflow_is_an_error() {
    for mut d in [device(), permissive()] {
        // 65536 x 65536 rgba8 overflows a u32 multiply
        let e = d.create_texture(65536, 65536, 1, "rgba8unorm", false).unwrap_err();
        assert!(e.contains("dimension limit"), "{}", e);
        let e = d.create_texture(u32::MAX, u32::MAX, 1, "rgba32float", false).unwrap_err();
        assert!(e.contains("dimension limit"), "{}", e);
        // inside the dimension limit but over the byte limit
        let e = d.create_texture(8192, 8192, 1, "rgba32float", false).unwrap_err();
        assert!(e.contains("byte limit"), "{}", e);
        let e = d.create_texture(4, 4, 33, "rgba8unorm", false).unwrap_err();
        assert!(e.contains("mip"), "{}", e);
    }
}

#[test]
fn texture_overflow_is_an_error_in_the_backend_too() {
    // Backends are public: with limits that admit anything, the checked arithmetic is what stands in the way.
    let huge = Limits {
        max_buffer_size: u64::MAX,
        max_storage_binding_size: u64::MAX,
        max_uniform_binding_size: u64::MAX,
        max_texture_dimension: u32::MAX,
        max_workgroups_per_dimension: u32::MAX,
        max_workgroup_size: (u32::MAX, u32::MAX, u32::MAX),
        max_invocations_per_workgroup: u32::MAX,
        max_bind_groups: u32::MAX,
        max_storage_buffers_per_stage: u32::MAX,
        max_uniform_buffers_per_stage: u32::MAX,
    };
    let mut f = fake().with_limits(huge);
    let desc = TextureDesc { width: u32::MAX, height: u32::MAX, mips: 1, format: wj_gpu::formats::Format::Rgba32Float, render_target: false };
    assert!(f.create_texture(&desc).unwrap_err().contains("overflows"));
    assert!(padded_bytes_per_row(65536, 65536).unwrap_err().contains("overflows"));
}

#[test]
fn texture_write_and_read_are_checked_by_the_device() {
    let mut d = Device::new(Box::new(Permissive::new())).unwrap();
    let t = d.create_texture(4, 4, 2, "rgba8unorm", false).unwrap();
    assert!(d.write_texture(t, 0, &[0u8; 10]).unwrap_err().contains("does not match"));
    assert!(d.write_texture(t, 2, &[0u8; 4]).unwrap_err().contains("out of range"));
    assert!(d.write_texture(t, u32::MAX, &[0u8; 4]).unwrap_err().contains("out of range"));
    assert!(d.read_texture(t, 7).unwrap_err().contains("out of range"));
    assert!(d.read_texture(t, u32::MAX).unwrap_err().contains("out of range"));
}

#[test]
fn dispatch_thread_count_overflow_is_an_error() {
    // Device refuses an over-limit dispatch before any backend sees it ...
    for mut d in [device(), permissive()] {
        let s = d.create_shader(COMPUTE_WGSL).unwrap();
        let p = d.create_compute_pipeline(s, "iota_u32").unwrap();
        let b = d.create_buffer("storage", 16).unwrap();
        let e = d
            .dispatch(&compute(p, &[(0, 0, b)], (u32::MAX, u32::MAX, u32::MAX)))
            .unwrap_err();
        assert!(e.contains("exceeds"), "{}", e);
    }
    // ... and the fake's own u64 thread count is checked when it is driven directly.
    let mut f = fake();
    let s = f.create_shader(COMPUTE_WGSL).unwrap();
    let p = f.create_compute_pipeline(s, "iota_u32").unwrap();
    let b = f.create_buffer(BufferKind::Storage, 16).unwrap();
    let pass = PassDesc {
        kind: PassKind::Compute { pipeline: p },
        binds: vec![BindEntry { group: 0, binding: 0, target: BindTarget::Buffer(b) }],
        colors: Vec::new(),
        depth: None,
        draws: Vec::new(),
        dispatches: vec![[u32::MAX; 3]],
    };
    assert!(f.submit(&pass).unwrap_err().contains("overflows"));
}

// ---- The fake never selects a program by name or substring, and never swaps a user's shader ----------------

#[test]
fn a_user_shader_is_never_replaced_by_a_built_in() {
    let mut d = device();
    // Same entry name as a built-in, different source: refused, not silently run as `double_u32`.
    let user = "@group(0) @binding(0) var<storage, read_write> data: array<u32>;\n\
                @compute @workgroup_size(64) fn double_u32(@builtin(global_invocation_id) id: vec3<u32>) { data[id.x] = 7u; }\n";
    let e = d.create_shader(user).unwrap_err();
    assert!(e.contains("cannot execute WGSL") && e.contains("never substituted"), "{}", e);
}

#[test]
fn entry_points_match_exactly_never_by_substring() {
    let mut d = device();
    let s = d.create_shader(COMPUTE_WGSL).unwrap();
    // "u32" and "data" both occur in the source text; neither is an entry point.
    for bad in ["u32", "data", "iota", "double_u32 ", "IOTA_U32", ""] {
        let e = d.create_compute_pipeline(s, bad).unwrap_err();
        assert!(e.contains("not registered"), "`{}`: {}", bad, e);
    }
    assert!(d.create_compute_pipeline(s, "iota_u32").is_ok());
    let r = d.create_shader(RENDER_WGSL).unwrap();
    let e = d.create_compute_pipeline(r, "vs_main").unwrap_err();
    assert!(e.contains("not a compute entry"), "{}", e);
}

#[test]
fn render_entries_are_typed() {
    let mut d = device();
    let r = d.create_shader(RENDER_WGSL).unwrap();
    // vertex and fragment entries swapped
    let e = d
        .create_render_pipeline(&render_pipeline(r, "fs_main", "vs_main"))
        .unwrap_err();
    assert!(e.contains("not a vertex entry"), "{}", e);
}

#[test]
fn the_program_is_fixed_when_the_pipeline_is_created() {
    // The same source registered with the compute entries swapped runs the swapped programs.
    let swapped = FakeBackend::hardware().with_shader(
        COMPUTE_WGSL,
        &[("iota_u32", FakeEntry::Compute(wj_gpu::FakeProgram::DoubleU32)), ("double_u32", FakeEntry::Compute(wj_gpu::FakeProgram::IotaU32))],
    );
    let mut d = Device::new(Box::new(swapped)).unwrap();
    let s = d.create_shader(COMPUTE_WGSL).unwrap();
    let p = d.create_compute_pipeline(s, "iota_u32").unwrap();
    let b = d.create_buffer("storage", 16).unwrap();
    d.write_buffer(b, 0, &[1, 0, 0, 0, 2, 0, 0, 0, 3, 0, 0, 0, 4, 0, 0, 0])
        .unwrap();
    d.dispatch(&compute(p, &[(0, 0, b)], (1, 1, 1))).unwrap();
    assert_eq!(
        u32s(&d.read_buffer(b, 0, 16).unwrap()),
        vec![2, 4, 6, 8],
        "registration, not the entry name, picks the program"
    );
}

#[test]
fn a_fake_without_f16_reports_no_f16() {
    let f = device().features();
    assert!(
        !f.shader_f16 && !f.shader_f64 && !f.timestamp_query,
        "{:?}",
        f
    );
    assert!(
        f.precise_math,
        "the fake's exact CPU arithmetic is precise math, really applied"
    );
    let on = Features {
        shader_f16: true,
        shader_f64: true,
        ..Features::NONE
    };
    assert_eq!(
        Device::new(Box::new(fake().with_features(on)))
            .unwrap()
            .features(),
        on,
        "the device reports its backend's features"
    );
}

// ---- Every `Limits` field is enforced by `Device`: each check is shown against a backend that checks nothing ----

fn permissive_with(change: impl FnOnce(&mut Limits)) -> Device {
    let mut p = Permissive::new();
    change(&mut p.limits);
    Device::new(Box::new(p)).unwrap()
}

#[test]
fn the_device_reports_the_limits_it_enforces() {
    let d = permissive_with(|l| l.max_bind_groups = 2);
    assert_eq!(
        d.limits(),
        Limits {
            max_bind_groups: 2,
            ..Limits::WEBGPU_DEFAULT
        }
    );
}

#[test]
fn storage_binding_size_is_enforced() {
    let mut d = permissive_with(|l| l.max_storage_binding_size = 64);
    assert!(d.create_buffer("storage", 64).is_ok());
    let e = d.create_buffer("storage", 65).unwrap_err();
    assert!(e.contains("storage binding limit"), "{}", e);
    assert!(
        d.create_buffer("uniform", 65).is_ok(),
        "only storage buffers bind as storage"
    );
}

fn shader_with(d: &mut Device, size: &str) -> wj_gpu::Handle {
    let wgsl = format!("@compute @workgroup_size({}) fn main() {{}}\n", size);
    d.create_shader(&wgsl).unwrap()
}

#[test]
fn workgroup_size_is_enforced_per_axis() {
    let mut d = permissive_with(|_| ());
    for ok in ["256", "1, 256", "1, 1, 64", "4, 4, 4"] {
        let s = shader_with(&mut d, ok);
        assert!(d.create_compute_pipeline(s, "main").is_ok(), "{}", ok);
    }
    for (over, what) in [
        ("257", "x"),
        ("1, 257", "y"),
        ("1, 1, 65", "z"),
        ("0x101u", "hex x"),
    ] {
        let s = shader_with(&mut d, over);
        let e = d.create_compute_pipeline(s, "main").unwrap_err();
        assert!(e.contains("per-axis limit"), "{}: {}", what, e);
    }
    let s = shader_with(&mut d, "0, 1");
    assert!(d
        .create_compute_pipeline(s, "main")
        .unwrap_err()
        .contains("zero axis"));
}

#[test]
fn invocations_per_workgroup_are_enforced() {
    let mut d = permissive_with(|_| ());
    let s = shader_with(&mut d, "16, 16, 1");
    assert!(
        d.create_compute_pipeline(s, "main").is_ok(),
        "256 invocations is the limit, not over it"
    );
    let s = shader_with(&mut d, "16, 16, 2");
    let e = d.create_compute_pipeline(s, "main").unwrap_err();
    assert!(
        e.contains("512 invocations") && e.contains("per-workgroup limit"),
        "{}",
        e
    );
    // Each axis within its own limit, the product far past u32: checked arithmetic, still an Err.
    let mut d = permissive_with(|l| l.max_workgroup_size = (u32::MAX, u32::MAX, u32::MAX));
    let s = shader_with(&mut d, "65536, 65536, 65536");
    assert!(d
        .create_compute_pipeline(s, "main")
        .unwrap_err()
        .contains("per-workgroup limit"));
}

#[test]
fn a_workgroup_size_the_device_cannot_read_is_an_error() {
    let mut d = permissive_with(|_| ());
    let wgsl = "override n: u32 = 64;\n@compute @workgroup_size(n) fn main() {}\n";
    let s = d.create_shader(wgsl).unwrap();
    let e = d.create_compute_pipeline(s, "main").unwrap_err();
    assert!(
        e.contains("workgroup_size") && e.contains("override constant"),
        "{}",
        e
    );
}

#[test]
fn bind_group_index_is_enforced() {
    let mut d = permissive_with(|l| l.max_bind_groups = 2);
    let s = shader_with(&mut d, "1");
    let p = d.create_compute_pipeline(s, "main").unwrap();
    let b = d.create_buffer("storage", 4).unwrap();
    assert!(d.dispatch(&compute(p, &[(1, 0, b)], (1, 1, 1))).is_ok());
    let e = d
        .dispatch(&compute(p, &[(2, 0, b)], (1, 1, 1)))
        .unwrap_err();
    assert!(e.contains("bind group limit"), "{}", e);
}

#[test]
fn storage_buffers_per_stage_are_enforced() {
    let mut d = permissive_with(|l| l.max_storage_buffers_per_stage = 2);
    let s = shader_with(&mut d, "1");
    let p = d.create_compute_pipeline(s, "main").unwrap();
    let (a, b, c) = (
        d.create_buffer("storage", 4).unwrap(),
        d.create_buffer("storage", 4).unwrap(),
        d.create_buffer("storage", 4).unwrap(),
    );
    let u = d.create_buffer("uniform", 16).unwrap();
    assert!(
        d.dispatch(&compute(p, &[(0, 0, a), (0, 1, b), (0, 2, u)], (1, 1, 1)))
            .is_ok(),
        "a uniform buffer does not count"
    );
    let e = d
        .dispatch(&compute(p, &[(0, 0, a), (0, 1, b), (0, 2, c)], (1, 1, 1)))
        .unwrap_err();
    assert!(
        e.contains("3 storage buffers") && e.contains("storage buffers per stage"),
        "{}",
        e
    );
}

#[test]
fn uniform_binding_size_is_enforced() {
    let mut d = permissive_with(|l| l.max_uniform_binding_size = 64);
    assert!(d.create_buffer("uniform", 64).is_ok());
    let e = d.create_buffer("uniform", 65).unwrap_err();
    assert!(e.contains("uniform binding limit"), "{}", e);
    assert!(
        d.create_buffer("storage", 65).is_ok(),
        "only uniform buffers bind as uniform"
    );
}

#[test]
fn uniform_buffers_per_stage_are_enforced() {
    let mut d = permissive_with(|l| l.max_uniform_buffers_per_stage = 2);
    let s = shader_with(&mut d, "1");
    let p = d.create_compute_pipeline(s, "main").unwrap();
    let (a, b, c) = (
        d.create_buffer("uniform", 16).unwrap(),
        d.create_buffer("uniform", 16).unwrap(),
        d.create_buffer("uniform", 16).unwrap(),
    );
    let st = d.create_buffer("storage", 4).unwrap();
    assert!(
        d.dispatch(&compute(p, &[(0, 0, a), (0, 1, b), (0, 2, st)], (1, 1, 1)))
            .is_ok(),
        "a storage buffer does not count"
    );
    let e = d
        .dispatch(&compute(p, &[(0, 0, a), (0, 1, b), (0, 2, c)], (1, 1, 1)))
        .unwrap_err();
    assert!(
        e.contains("3 uniform buffers") && e.contains("uniform buffers per stage"),
        "{}",
        e
    );
}

/// WGSL lets whitespace and comments stand between `@`, the attribute name and `(`: an oversized workgroup spelled
/// that way is refused like any other, and an attribute whose `(` is never closed is an error, never "no size".
#[test]
fn workgroup_size_spelled_with_whitespace_or_comments_is_still_enforced() {
    let mut d = permissive_with(|_| ());
    for (wgsl, want) in [
        (
            "@compute @ workgroup_size(1024) fn main() {}\n",
            "per-axis limit",
        ),
        (
            "@compute @/*c*/workgroup_size(1024) fn main() {}\n",
            "per-axis limit",
        ),
        ("@compute @workgroup_size(1024 fn main() {}\n", "unclosed"),
    ] {
        let s = d.create_shader(wgsl).unwrap();
        let e = d.create_compute_pipeline(s, "main").unwrap_err();
        assert!(e.contains(want), "{}: {}", wgsl, e);
    }
}

#[test]
fn a_const_sized_workgroup_is_read_and_checked() {
    let mut d = permissive_with(|_| ());
    let s = d
        .create_shader("const N: u32 = 64u;\n@compute @workgroup_size(N) fn main() {}\n")
        .unwrap();
    assert!(d.create_compute_pipeline(s, "main").is_ok());
    let s = d
        .create_shader("const N = 512;\n@compute @workgroup_size(N) fn main() {}\n")
        .unwrap();
    let e = d.create_compute_pipeline(s, "main").unwrap_err();
    assert!(e.contains("per-axis limit"), "{}", e);
}
