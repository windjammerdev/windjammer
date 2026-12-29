//! Shared conformance suite: every case runs against the fake backend AND against real wgpu (when an adapter
//! exists). Real-adapter runs are named `real_*`; with `WJ_REQUIRE_GPU=1` a missing adapter fails them instead of
//! skipping. The cases use only the public `Device` API, so a behavior the fake has and the real backend lacks
//! (or the reverse) shows up as one side red.
mod common;
use common::*;
use wj_gpu::{Device, RenderPipelineDesc};

fn le(words: &[u32]) -> Vec<u8> {
    words.iter().flat_map(|w| w.to_le_bytes()).collect()
}

fn unaligned_buffer_ranges(d: &mut Device) {
    let b = d.create_buffer("storage", 10).unwrap();
    d.write_buffer(b, 0, &[0u8; 10]).unwrap();
    d.write_buffer(b, 3, &[1, 2, 3, 4, 5]).unwrap();
    assert_eq!(
        d.read_buffer(b, 0, 10).unwrap(),
        vec![0, 0, 0, 1, 2, 3, 4, 5, 0, 0]
    );
    assert_eq!(d.read_buffer(b, 5, 3).unwrap(), vec![3, 4, 5]);
    assert_eq!(d.read_buffer(b, 10, 0).unwrap(), Vec::<u8>::new());
    d.write_buffer(b, 8, &[9, 9]).unwrap();
    assert_eq!(d.read_buffer(b, 8, 2).unwrap(), vec![9, 9]);
}

fn compute_iota(d: &mut Device) {
    let s = d.create_shader(COMPUTE_WGSL).unwrap();
    let p = d.create_compute_pipeline(s, "iota_u32").unwrap();
    let b = d.create_buffer("storage", 256).unwrap();
    d.dispatch(&compute(p, &[(0, 0, b)], (1, 1, 1))).unwrap();
    assert_eq!(
        u32s(&d.read_buffer(b, 0, 256).unwrap()),
        (0..64).collect::<Vec<u32>>()
    );
}

fn double_four_elements(d: &mut Device) {
    let s = d.create_shader(GUARDED_WGSL).unwrap();
    let p = d.create_compute_pipeline(s, "double_guarded").unwrap();
    let b = d.create_buffer("storage", 16).unwrap();
    d.write_buffer(b, 0, &le(&[1, 2, 3, 4])).unwrap();
    d.dispatch(&compute(p, &[(0, 0, b)], (1, 1, 1))).unwrap();
    assert_eq!(u32s(&d.read_buffer(b, 0, 16).unwrap()), vec![2, 4, 6, 8]);
}

/// One pass, three workgroup counts: each dispatch runs, in order, over the same binds.
fn every_dispatch_in_a_pass_runs(d: &mut Device) {
    let s = d.create_shader(GUARDED_WGSL).unwrap();
    let p = d.create_compute_pipeline(s, "double_guarded").unwrap();
    let b = d.create_buffer("storage", 16).unwrap();
    d.write_buffer(b, 0, &le(&[1, 2, 3, 4])).unwrap();
    let mut desc = compute(p, &[(0, 0, b)], (1, 1, 1));
    desc.groups = vec![(1, 1, 1); 3];
    desc.timed = true;
    let t = d.dispatch(&desc).unwrap();
    assert_eq!(t.gpu_ns, None);
    assert_eq!(u32s(&d.read_buffer(b, 0, 16).unwrap()), vec![8, 16, 24, 32]);
}

/// G3 shape: many elements, many workgroups, bit-equal to a CPU reference.
fn compute_golden_434k(d: &mut Device) {
    let n: u32 = 434_000;
    let input: Vec<u32> = (0..n)
        .map(|i| i.wrapping_mul(2_654_435_761).wrapping_add(1))
        .collect();
    let s = d.create_shader(GUARDED_WGSL).unwrap();
    let p = d.create_compute_pipeline(s, "double_guarded").unwrap();
    let b = d.create_buffer("storage", u64::from(n) * 4).unwrap();
    d.write_buffer(b, 0, &le(&input)).unwrap();
    d.dispatch(&compute(p, &[(0, 0, b)], (n.div_ceil(64), 1, 1)))
        .unwrap();
    let got = u32s(&d.read_buffer(b, 0, u64::from(n) * 4).unwrap());
    let want: Vec<u32> = input.iter().map(|v| v.wrapping_mul(2)).collect();
    assert!(
        got == want,
        "the first differing element is {:?}",
        got.iter().zip(&want).position(|(a, b)| a != b)
    );
}

/// Gate G3 as the design states it: 434,000 structs (strand points, one vec4<f32> each) over 6,782 workgroups, the
/// result read back with `read_buffer` and required BIT-equal to a CPU reference (compared as bit patterns, so -0.0
/// against 0.0 or a NaN would count as a difference).
fn compute_golden_434k_strand_points(d: &mut Device) {
    let n: u32 = 434_000;
    let input = strand_points(n);
    let s = d.create_shader(STRAND_WGSL).unwrap();
    let p = d.create_compute_pipeline(s, "strand_step").unwrap();
    let bytes = u64::from(n) * 16;
    let b = d.create_buffer("storage", bytes).unwrap();
    d.write_buffer(b, 0, &f32x4_bytes(&input)).unwrap();
    assert_eq!(n.div_ceil(64), 6_782);
    d.dispatch(&compute(p, &[(0, 0, b)], (n.div_ceil(64), 1, 1)))
        .unwrap();
    let got = u32s(&d.read_buffer(b, 0, bytes).unwrap());
    let want: Vec<u32> = input
        .iter()
        .flat_map(|p| strand_step_cpu(*p).map(f32::to_bits))
        .collect();
    assert_eq!(got.len(), want.len());
    if let Some(i) = got.iter().zip(&want).position(|(a, b)| a != b) {
        panic!(
            "strand point {} lane {} is {:e} (bits {:#010x}), the CPU reference is {:e} (bits {:#010x}); input {:?}",
            i / 4,
            i % 4,
            f32::from_bits(got[i]),
            got[i],
            f32::from_bits(want[i]),
            want[i],
            input[i / 4]
        );
    }
}

fn texture_padding_round_trips(d: &mut Device) {
    for (fmt, bpt, w, h) in [
        ("rgba8unorm", 4u32, 65u32, 7u32),
        ("r32uint", 4, 3, 5),
        ("rgba32float", 16, 17, 3),
        ("r32float", 4, 64, 2),
    ] {
        let t = d.create_texture(w, h, 1, fmt, false).unwrap();
        let want: Vec<u8> = (0..w * h * bpt).map(|i| (i * 7 % 251) as u8).collect();
        d.write_texture(t, 0, &want).unwrap();
        let got = d.read_texture(t, 0).unwrap();
        assert_eq!(got.len(), want.len(), "{} tight length", fmt);
        assert_eq!(got, want, "{}", fmt);
    }
    let t = d.create_texture(8, 8, 3, "rgba8unorm", false).unwrap();
    d.write_texture(t, 1, &[9u8; 64]).unwrap();
    assert_eq!(d.read_texture(t, 1).unwrap(), vec![9u8; 64]);
    assert_eq!(d.read_texture(t, 2).unwrap().len(), 2 * 2 * 4);
}

fn render_clear_with_depth(d: &mut Device) {
    // Clear values are k/255 so every channel is exactly representable in unorm8: the
    // float->unorm8 conversion is exact for them (WebGPU spec, unorm conversion; 0.5 would
    // be 127.5, where drivers may legally round to 127 or 128).
    const CLEAR: [f64; 4] = [1.0, 128.0 / 255.0, 0.0, 1.0];
    const WANT: [u8; 4] = [255, 128, 0, 255];
    let s = d.create_shader(RENDER_WGSL).unwrap();
    let p = d
        .create_render_pipeline(&RenderPipelineDesc {
            depth: Some("depth32float".to_string()),
            ..render_pipeline(s, "vs_main", "fs_main")
        })
        .unwrap();
    let color = d.create_texture(65, 3, 1, "rgba8unorm", true).unwrap();
    let depth = d.create_texture(65, 3, 1, "depth32float", true).unwrap();
    let vb = d.create_buffer("vertex", 36).unwrap();
    let ib = d.create_buffer("index", 12).unwrap();
    let spec = render_pass(p, &[color], CLEAR, Some((depth, 1.0)), &[(vb, ib, 3, 1)]);
    d.render(&spec).unwrap();
    let px = d.read_texture(color, 0).unwrap();
    assert_eq!(px.len(), 65 * 3 * 4);
    if let Some(i) = px.chunks(4).position(|c| c != WANT) {
        panic!(
            "clear color: first mismatching pixel index {} (x={}, y={}) is {:?}, want {:?}",
            i,
            i % 65,
            i / 65,
            &px[i * 4..i * 4 + 4],
            WANT
        );
    }
    let z = d.read_texture(depth, 0).unwrap();
    assert!(
        z.chunks(4)
            .all(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]) == 1.0),
        "clear depth"
    );
}

fn bad_input_is_an_error_not_a_panic(d: &mut Device) {
    assert!(d.create_shader("  ").is_err());
    assert!(d.create_shader("this is not wgsl {{{").is_err());
    let s = d.create_shader(COMPUTE_WGSL).unwrap();
    let e = d.create_compute_pipeline(s, "nope").unwrap_err();
    assert!(e.contains("nope"), "{}", e);
    let p = d.create_compute_pipeline(s, "iota_u32").unwrap();
    // nothing bound where the shader reads binding (0,0)
    assert!(d.dispatch(&compute(p, &[], (1, 1, 1))).is_err());
    let b = d.create_buffer("storage", 16).unwrap();
    // a group the pipeline does not have
    assert!(d.dispatch(&compute(p, &[(7, 0, b)], (1, 1, 1))).is_err());
    // the device stays usable after every error
    d.dispatch(&compute(p, &[(0, 0, b)], (1, 1, 1))).unwrap();
}

fn releasing_everything_leaves_nothing_live(d: &mut Device) {
    let before = d.live_resources();
    let b = d.create_buffer("storage", 16).unwrap();
    let t = d.create_texture(4, 4, 1, "rgba8unorm", false).unwrap();
    let s = d.create_shader(COMPUTE_WGSL).unwrap();
    let p = d.create_compute_pipeline(s, "iota_u32").unwrap();
    assert_eq!(d.live_resources(), before + 4);
    for h in [b, t, s, p] {
        d.release(h).unwrap();
    }
    assert_eq!(d.live_resources(), before);
}

/// Every adapter that runs the suite meets the WebGPU defaults the shared cases rely on, and reports a name.
fn features_and_limits_are_reported(d: &mut Device) {
    let l = d.limits();
    let w = wj_gpu::Limits::WEBGPU_DEFAULT;
    assert!(
        l.max_buffer_size >= w.max_buffer_size
            && l.max_storage_binding_size >= w.max_storage_binding_size,
        "{:?}",
        l
    );
    assert!(l.max_storage_binding_size <= l.max_buffer_size, "{:?}", l);
    assert!(
        l.max_texture_dimension >= w.max_texture_dimension,
        "{:?}",
        l
    );
    assert!(
        l.max_workgroups_per_dimension >= w.max_workgroups_per_dimension,
        "{:?}",
        l
    );
    let ((x, y, z), (wx, wy, wz)) = (l.max_workgroup_size, w.max_workgroup_size);
    assert!(x >= wx && y >= wy && z >= wz, "{:?}", l);
    assert!(
        l.max_invocations_per_workgroup >= w.max_invocations_per_workgroup,
        "{:?}",
        l
    );
    assert!(
        l.max_bind_groups >= w.max_bind_groups
            && l.max_storage_buffers_per_stage >= w.max_storage_buffers_per_stage,
        "{:?}",
        l
    );
    assert!(
        l.max_uniform_binding_size >= w.max_uniform_binding_size
            && l.max_uniform_buffers_per_stage >= w.max_uniform_buffers_per_stage,
        "{:?}",
        l
    );
    assert!(!d.adapter_info().name.is_empty());
    // Asking twice gives the same answer: the reports are facts of the open device, not probes.
    assert_eq!(d.features(), d.features());
    assert_eq!(d.limits(), l);
}

/// Open `n` devices from `n` threads released by a barrier at the same instant, then do a trivial operation on each.
/// On the fake backend this proves the API is usable concurrently; on real hardware it reproduces the
/// Vulkan loader race in concurrent instance creation (Colab job 42) when `open` is not process-serialized.
fn concurrent_open(n: usize, open: fn() -> Option<Device>) {
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(n));
    let threads: Vec<_> = (0..n)
        .map(|i| {
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                barrier.wait();
                let Some(mut d) = open() else { return false };
                let b = d.create_buffer("storage", 16).unwrap();
                d.write_buffer(b, 0, &[i as u8; 16]).unwrap();
                assert_eq!(
                    d.read_buffer(b, 0, 16).unwrap(),
                    vec![i as u8; 16],
                    "thread {}",
                    i
                );
                true
            })
        })
        .collect();
    let opened: Vec<bool> = threads
        .into_iter()
        .map(|t| t.join().expect("a thread panicked while opening"))
        .collect();
    assert!(
        opened.iter().all(|o| *o == opened[0]),
        "devices opened on some threads only: {:?}",
        opened
    );
}

/// `n` threads open and use a device, wait for each other, then drop their devices at the same instant. A hang
/// (a deadlock in concurrent device destruction, Colab job 43) fails after 120 s instead of stalling the suite.
fn concurrent_drop(n: usize, open: fn() -> Option<Device>) {
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(n));
    let (tx, rx) = std::sync::mpsc::channel();
    for i in 0..n {
        let (barrier, tx) = (barrier.clone(), tx.clone());
        std::thread::spawn(move || {
            let d = open().map(|mut d| {
                let b = d.create_buffer("storage", 16).unwrap();
                d.write_buffer(b, 0, &[i as u8; 16]).unwrap();
                d
            });
            let had = d.is_some();
            barrier.wait();
            drop(d);
            let _ = tx.send(had);
        });
    }
    drop(tx);
    let mut done = Vec::new();
    for _ in 0..n {
        done.push(
            rx.recv_timeout(std::time::Duration::from_secs(120))
                .expect("concurrent drops did not finish within 120 s: deadlock"),
        );
    }
    assert!(
        done.iter().all(|o| *o == done[0]),
        "devices opened on some threads only: {:?}",
        done
    );
}

#[test]
fn eight_threads_drop_fake_devices_at_once() {
    concurrent_drop(8, || Some(device()));
}

#[test]
fn eight_threads_drop_real_devices_at_once() {
    concurrent_drop(8, real_device);
}

#[test]
fn eight_threads_open_fake_devices_at_once() {
    concurrent_open(8, || Some(device()));
}

#[test]
fn eight_threads_open_real_devices_at_once() {
    concurrent_open(8, real_device);
}

macro_rules! conformance {
    ($($name:ident),* $(,)?) => {
        mod on_fake { use super::*; $( #[test] fn $name() { let mut d = device(); super::$name(&mut d); } )* }
        mod on_real { use super::*; $( #[test] fn $name() { if let Some(mut d) = real_device() { super::$name(&mut d); } } )* }
    };
}

conformance!(
    unaligned_buffer_ranges,
    compute_iota,
    double_four_elements,
    every_dispatch_in_a_pass_runs,
    compute_golden_434k,
    compute_golden_434k_strand_points,
    texture_padding_round_trips,
    render_clear_with_depth,
    bad_input_is_an_error_not_a_panic,
    releasing_everything_leaves_nothing_live,
    features_and_limits_are_reported,
);

/// Without the feature `on_real` cases cannot run; under `WJ_REQUIRE_GPU=1` that must be loud, not a green skip.
#[test]
fn require_gpu_is_not_satisfied_by_a_featureless_build() {
    if gpu_required() {
        let built_with_gpu = cfg!(feature = "wgpu-backend");
        assert!(
            built_with_gpu,
            "WJ_REQUIRE_GPU=1 needs the wgpu-backend feature"
        );
    }
}

#[cfg(feature = "wgpu-backend")]
mod real_only {
    use super::*;

    #[test]
    fn the_adapter_is_hardware_and_reports_itself() {
        let Some(d) = real_device() else { return };
        let info = d.adapter_info();
        eprintln!(
            "adapter: {} / {} / {} / {} vendor={:#x} device={:#x} features={:?}",
            info.name,
            info.backend,
            info.driver,
            info.device_type,
            info.vendor_id,
            info.device_id,
            d.features()
        );
        assert!(
            !d.features().precise_math,
            "precise math is not applied on the real path yet, so it must not be reported"
        );
        assert!(!info.name.is_empty() && info.backend != "fake");
        // With the test switch on a GPU-less lane the adapter is software; `open_refuses_what_only_the_test_switch_admits`
        // holds the policy there.
        #[cfg(not(feature = "software-adapter-for-tests"))]
        wj_gpu::check_adapter(&info).unwrap();
    }

    /// Gate G2 on a real driver stack. The test switch prefers hardware, so when it hands back a software adapter the
    /// machine has none, and `Device::open` must then refuse by name what the switch admitted (the lavapipe lane).
    /// When it hands back hardware, `Device::open` must open hardware too.
    #[cfg(feature = "software-adapter-for-tests")]
    #[test]
    fn open_refuses_what_only_the_test_switch_admits() {
        let Some(switched) = real_device() else {
            return;
        };
        let info = switched.adapter_info();
        match wj_gpu::check_adapter(&info) {
            Ok(()) => {
                let d = Device::open()
                    .expect("the test switch found hardware, so Device::open must open it");
                wj_gpu::check_adapter(&d.adapter_info())
                    .expect("Device::open picked a software adapter");
            }
            Err(_) => {
                let e = Device::open().err().unwrap_or_else(|| {
                    panic!(
                        "Device::open admitted software adapter \"{}\": only the test switch may",
                        info.name
                    )
                });
                assert!(
                    e.contains("refusing software adapter") && e.contains(&info.name),
                    "refusal does not name {}: {}",
                    info.name,
                    e
                );
            }
        }
    }

    /// Lavapipe's ids as wgpu reports them on the lavapipe lane: Vulkan's Mesa vendor id 0x10005, device 0, type cpu.
    /// Honeykrisp (Apple Silicon hardware) reports the same ids, so they are not in the software id table: the refusal
    /// comes from the cpu type, and with type, name and driver made innocent the same ids are admitted.
    #[cfg(feature = "software-adapter-for-tests")]
    #[test]
    fn a_real_lavapipe_reports_mesas_ids_and_is_refused_by_its_type() {
        let Some(switched) = real_device() else {
            return;
        };
        let info = switched.adapter_info();
        if !info.name.to_lowercase().contains("llvmpipe") {
            return; // not lavapipe: nothing to pin here
        }
        assert_eq!(
            (info.vendor_id, info.device_id, info.device_type.as_str()),
            (0x10005, 0, "cpu"),
            "lavapipe reports: {:?}",
            info
        );
        let e = wj_gpu::check_adapter(&info).unwrap_err();
        assert!(e.contains("its device type is cpu"), "{}", e);
        let anonymous = wj_gpu::AdapterInfo {
            name: "Innocent GPU".to_string(),
            driver: "innocent driver".to_string(),
            device_type: "integrated".to_string(),
            ..info.clone()
        };
        assert_eq!(
            wj_gpu::check_adapter(&anonymous),
            Ok(()),
            "Mesa's ids alone must not refuse an adapter (Honeykrisp reports them)"
        );
    }

    /// The device profile of this machine as JSON: adapter_info, limits and features, to `WJ_GPU_PROFILE_OUT` when set
    /// (else the test's temporary directory), and to stderr. The JSON is written by hand: the crate has no JSON dependency.
    #[test]
    fn profile_dump() {
        let Some(d) = real_device() else { return };
        let (i, l, f) = (d.adapter_info(), d.limits(), d.features());
        let s = |v: &str| {
            format!(
                "\"{}\"",
                v.replace('\\', "\\\\")
                    .replace('"', "\\\"")
                    .replace('\n', "\\n")
            )
        };
        let (wx, wy, wz) = l.max_workgroup_size;
        let json = format!(
            "{{\n  \"adapter_info\": {{\"name\": {}, \"backend\": {}, \"driver\": {}, \"device_type\": {}, \"vendor_id\": {}, \"device_id\": {}}},\n  \
             \"limits\": {{\"max_buffer_size\": {}, \"max_storage_binding_size\": {}, \"max_texture_dimension\": {}, \
             \"max_workgroups_per_dimension\": {}, \"max_workgroup_size\": [{}, {}, {}], \"max_invocations_per_workgroup\": {}, \
             \"max_bind_groups\": {}, \"max_storage_buffers_per_stage\": {}, \
             \"max_uniform_binding_size\": {}, \"max_uniform_buffers_per_stage\": {}}},\n  \
             \"features\": {{\"shader_f16\": {}, \"shader_f64\": {}, \"timestamp_query\": {}, \"precise_math\": {}}}\n}}\n",
            s(&i.name),
            s(&i.backend),
            s(&i.driver),
            s(&i.device_type),
            i.vendor_id,
            i.device_id,
            l.max_buffer_size,
            l.max_storage_binding_size,
            l.max_texture_dimension,
            l.max_workgroups_per_dimension,
            wx,
            wy,
            wz,
            l.max_invocations_per_workgroup,
            l.max_bind_groups,
            l.max_storage_buffers_per_stage,
            l.max_uniform_binding_size,
            l.max_uniform_buffers_per_stage,
            f.shader_f16,
            f.shader_f64,
            f.timestamp_query,
            f.precise_math
        );
        let path = std::env::var_os("WJ_GPU_PROFILE_OUT")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| {
                std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("wj_gpu_profile.json")
            });
        std::fs::write(&path, &json)
            .unwrap_or_else(|e| panic!("writing {}: {}", path.display(), e));
        eprintln!("profile ({}):\n{}", path.display(), json);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), json);
    }

    /// Two real devices at once: a handle of one is refused by the other, even where the other has a live resource
    /// at the same slot.
    #[test]
    fn a_real_handle_from_another_device_is_refused() {
        let (Some(mut a), Some(mut b)) = (real_device(), real_device()) else {
            return;
        };
        let ha = a.create_buffer("storage", 16).unwrap();
        let hb = b.create_buffer("storage", 16).unwrap();
        assert_eq!(
            (ha.index, ha.generation),
            (hb.index, hb.generation),
            "both devices issued slot 0 first"
        );
        let e = b.read_buffer(ha, 0, 16).unwrap_err();
        assert!(e.contains("belongs to another device"), "{}", e);
        assert!(b
            .release(ha)
            .unwrap_err()
            .contains("belongs to another device"));
        assert_eq!(
            b.read_buffer(hb, 0, 16).unwrap().len(),
            16,
            "b's own resource is untouched"
        );
        a.release(ha).unwrap();
    }

    const DRAW_WGSL: &str = "struct Out { @location(0) a: vec4<f32>, @location(1) b: u32 }\n\
@vertex fn vs(@location(0) p: vec3<f32>) -> @builtin(position) vec4<f32> { return vec4<f32>(p.x, p.y, 0.5, 1.0); }\n\
@fragment fn fs() -> Out { var o: Out; o.a = vec4<f32>(0.25, 0.5, 0.75, 1.0); o.b = 7u; return o; }\n";

    /// G4 shape: a 37x23 indexed draw into rgba32float + r32uint + depth32float, read back tight.
    #[test]
    fn draw_indexed_37x23_into_three_targets() {
        let Some(mut d) = real_device() else { return };
        let s = d.create_shader(DRAW_WGSL).unwrap();
        let p = d
            .create_render_pipeline(&RenderPipelineDesc {
                colors: strings(&["rgba32float", "r32uint"]),
                depth: Some("depth32float".to_string()),
                cull: "none".to_string(),
                ..render_pipeline(s, "vs", "fs")
            })
            .unwrap();
        let (w, h) = (37u32, 23u32);
        let a = d.create_texture(w, h, 1, "rgba32float", true).unwrap();
        let b = d.create_texture(w, h, 1, "r32uint", true).unwrap();
        let z = d.create_texture(w, h, 1, "depth32float", true).unwrap();
        let verts: Vec<u8> = [-1.0f32, -1.0, 0.0, 3.0, -1.0, 0.0, -1.0, 3.0, 0.0]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        let vb = d.create_buffer("vertex", 36).unwrap();
        d.write_buffer(vb, 0, &verts).unwrap();
        let ib = d.create_buffer("index", 12).unwrap();
        d.write_buffer(ib, 0, &le(&[0, 1, 2])).unwrap();
        let spec = render_pass(p, &[a, b], [0.0; 4], Some((z, 1.0)), &[(vb, ib, 3, 1)]);
        d.render(&spec).unwrap();
        let pa = d.read_texture(a, 0).unwrap();
        assert_eq!(pa.len(), (w * h * 16) as usize);
        for px in pa.chunks(16) {
            let f: Vec<f32> = px
                .chunks(4)
                .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
                .collect();
            assert_eq!(f, vec![0.25, 0.5, 0.75, 1.0]);
        }
        assert!(u32s(&d.read_texture(b, 0).unwrap()).iter().all(|v| *v == 7));
        let depth = d.read_texture(z, 0).unwrap();
        assert!(depth
            .chunks(4)
            .all(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]) == 0.5));
    }

    /// Per-vertex `(x, y, z, id)`: the id rides flat to the fragment, which writes it to the r32uint target and
    /// `(id, depth, 0, 1)` to the rgba32float one.
    const ID_DEPTH_WGSL: &str = "struct V { @builtin(position) pos: vec4<f32>, @location(0) @interpolate(flat) id: u32 }\n\
struct Out { @location(0) a: vec4<f32>, @location(1) b: u32 }\n\
@vertex fn vs(@location(0) p: vec4<f32>) -> V { var v: V; v.pos = vec4<f32>(p.x, p.y, p.z, 1.0); v.id = u32(p.w); return v; }\n\
@fragment fn fs(v: V) -> Out { var o: Out; o.a = vec4<f32>(f32(v.id), v.pos.z, 0.0, 1.0); o.b = v.id; return o; }\n";

    /// Gate G4: one `draw_indexed` of two triangles with distinct ids and depths into 37x23 rgba32float + r32uint +
    /// depth32float, checked at named texels. The NEAR triangle (id 22, depth 0.25) comes first in the index buffer
    /// and the FAR one (id 11, depth 0.75) second, so at the texel they share only the depth test keeps the near one.
    /// In texel space the far triangle covers `x + y < 28`, the near one `x > 8, y > 8, x + y < 48`; every named
    /// texel center sits at least 2 texels from every edge, so no rasterization rule can move it. Both depths are
    /// constant across their triangle and exact in f32.
    #[test]
    fn draw_indexed_37x23_ids_and_depth_at_named_texels() {
        const FAR: (u32, f32) = (11, 0.75);
        const NEAR: (u32, f32) = (22, 0.25);
        const CLEAR: (u32, f32) = (0, 1.0);
        // (x, y, what covers it, what it must hold)
        // (12, 20) and (12, 2) mirror each other across the middle row and hold different ids, so rows read back
        // in the wrong order fail here.
        const TEXELS: [(u32, u32, &str, (u32, f32)); 7] = [
            (2, 2, "far only", FAR),
            (2, 20, "far only", FAR),
            (12, 2, "far only", FAR),
            (12, 12, "near over far", NEAR),
            (12, 20, "near only", NEAR),
            (25, 12, "near only", NEAR),
            (34, 20, "neither (clear)", CLEAR),
        ];
        let Some(mut d) = real_device() else { return };
        let (w, h) = (37u32, 23u32);
        // texel-space corner -> NDC (y up, row 0 at the top)
        let ndc = |x: f32, y: f32| [x / w as f32 * 2.0 - 1.0, 1.0 - y / h as f32 * 2.0];
        let mut verts: Vec<f32> = Vec::new();
        for (corners, (id, z)) in [
            ([(8.0, 8.0), (40.0, 8.0), (8.0, 40.0)], NEAR),
            ([(-1.0, -1.0), (29.0, -1.0), (-1.0, 29.0)], FAR),
        ] {
            for (x, y) in corners {
                let [nx, ny] = ndc(x, y);
                verts.extend([nx, ny, z, id as f32]);
            }
        }
        let s = d.create_shader(ID_DEPTH_WGSL).unwrap();
        let p = d
            .create_render_pipeline(&RenderPipelineDesc {
                vertex_layout: strings(&["float32x4"]),
                colors: strings(&["rgba32float", "r32uint"]),
                depth: Some("depth32float".to_string()),
                cull: "none".to_string(),
                ..render_pipeline(s, "vs", "fs")
            })
            .unwrap();
        let a = d.create_texture(w, h, 1, "rgba32float", true).unwrap();
        let b = d.create_texture(w, h, 1, "r32uint", true).unwrap();
        let z = d.create_texture(w, h, 1, "depth32float", true).unwrap();
        let vb = d.create_buffer("vertex", 6 * 16).unwrap();
        d.write_buffer(
            vb,
            0,
            &verts
                .iter()
                .flat_map(|v| v.to_le_bytes())
                .collect::<Vec<u8>>(),
        )
        .unwrap();
        let ib = d.create_buffer("index", 6 * 4).unwrap();
        d.write_buffer(ib, 0, &le(&[0, 1, 2, 3, 4, 5])).unwrap();
        let spec = render_pass(p, &[a, b], [0.0; 4], Some((z, CLEAR.1)), &[(vb, ib, 6, 1)]);
        d.render(&spec).unwrap();
        let f32s = |bytes: Vec<u8>| -> Vec<f32> {
            bytes
                .chunks(4)
                .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
                .collect()
        };
        let ids = u32s(&d.read_texture(b, 0).unwrap());
        let depth = f32s(d.read_texture(z, 0).unwrap());
        let color = f32s(d.read_texture(a, 0).unwrap());
        assert_eq!(
            (ids.len(), depth.len(), color.len()),
            ((w * h) as usize, (w * h) as usize, (w * h * 4) as usize)
        );
        for (x, y, what, (id, dz)) in TEXELS {
            let i = (y * w + x) as usize;
            let got = (ids[i], depth[i], &color[i * 4..i * 4 + 4]);
            let want_color: [f32; 4] = if id == 0 {
                [0.0; 4]
            } else {
                [id as f32, dz, 0.0, 1.0]
            };
            assert!(
                got.0 == id && got.1.to_bits() == dz.to_bits() && got.2 == want_color,
                "texel ({}, {}) [{}]: id {} depth {} color {:?}, want id {} depth {} color {:?}",
                x,
                y,
                what,
                got.0,
                got.1,
                got.2,
                id,
                dz,
                want_color
            );
        }
    }

    #[test]
    fn a_shader_error_carries_the_driver_message() {
        let Some(mut d) = real_device() else { return };
        let e = d
            .create_shader("@compute @workgroup_size(1) fn f() { let x: u32 = 1.5; }")
            .unwrap_err();
        assert!(e.starts_with("create_shader failed:"), "{}", e);
    }
}
