#![allow(dead_code)]
use wj_gpu::backend::*;
use wj_gpu::{Device, FakeBackend, FakeEntry, FakeProgram};

pub fn info(name: &str, driver: &str, kind: DeviceKind) -> AdapterInfo {
    AdapterInfo {
        name: name.to_string(),
        backend: "vulkan".to_string(),
        driver: driver.to_string(),
        kind,
        vendor: 0,
        device: 0,
    }
}

/// An adapter known only by its type and vendor and device ids: name and driver say nothing.
pub fn info_ids(kind: DeviceKind, vendor: u32, device: u32) -> AdapterInfo {
    AdapterInfo {
        vendor,
        device,
        ..info("Innocent GPU", "innocent driver", kind)
    }
}

/// The fake, with exactly the two test shaders registered by identity. Any other source is refused.
pub fn fake() -> FakeBackend {
    FakeBackend::hardware()
        .with_shader(
            COMPUTE_WGSL,
            &[
                ("iota_u32", FakeEntry::Compute(FakeProgram::IotaU32)),
                ("double_u32", FakeEntry::Compute(FakeProgram::DoubleU32)),
            ],
        )
        .with_shader(
            GUARDED_WGSL,
            &[("double_guarded", FakeEntry::Compute(FakeProgram::DoubleU32))],
        )
        .with_shader(
            STRAND_WGSL,
            &[(
                "strand_step",
                FakeEntry::Compute(FakeProgram::StrandStepVec4F32),
            )],
        )
        .with_shader(
            RENDER_WGSL,
            &[
                ("vs_main", FakeEntry::Vertex),
                ("fs_main", FakeEntry::Fragment),
            ],
        )
}

pub fn device() -> Device {
    Device::new(Box::new(fake())).expect("fake hardware adapter is accepted")
}

/// A backend that accepts anything and checks nothing: whatever `Device` lets through reaches it. A test that
/// still sees an `Err` proves the check lives in `Device`, so every backend inherits it.
pub struct Permissive {
    pub limits: Limits,
    pub reached: u32,
}

impl Default for Permissive {
    fn default() -> Permissive {
        Permissive::new()
    }
}

impl Permissive {
    pub fn new() -> Permissive {
        Permissive { limits: Limits::WEBGPU_DEFAULT, reached: 0 }
    }
}

impl Backend for Permissive {
    fn info(&self) -> AdapterInfo {
        AdapterInfo {
            name: "Permissive".into(),
            backend: "test".into(),
            driver: String::new(),
            kind: DeviceKind::Discrete,
            vendor: 0,
            device: 0,
        }
    }
    fn supports_precise_math(&self) -> bool { true }
    fn supports_native_f64(&self) -> bool { false }
    fn limits(&self) -> Limits { self.limits }
    fn create_buffer(&mut self, _k: BufferKind, _s: u64) -> Result<u64, String> { self.reached += 1; Ok(1) }
    fn write_buffer(&mut self, _i: u64, _o: u64, _d: &[u8]) -> Result<(), String> { self.reached += 1; Ok(()) }
    fn read_buffer(&mut self, _i: u64, _o: u64, _l: u64) -> Result<Vec<u8>, String> { self.reached += 1; Ok(Vec::new()) }
    fn create_texture(&mut self, _d: &TextureDesc) -> Result<u64, String> { self.reached += 1; Ok(2) }
    fn write_texture(&mut self, _i: u64, _m: u32, _d: &[u8]) -> Result<(), String> { self.reached += 1; Ok(()) }
    fn read_texture_padded(&mut self, _i: u64, _m: u32) -> Result<PaddedImage, String> { self.reached += 1; Err("none".into()) }
    fn create_shader(&mut self, _w: &str) -> Result<u64, String> { Ok(3) }
    fn create_compute_pipeline(&mut self, _s: u64, _e: &str) -> Result<u64, String> { Ok(4) }
    fn create_render_pipeline(&mut self, _d: &RenderPipelineDesc) -> Result<u64, String> { Ok(5) }
    fn submit(&mut self, _p: &PassDesc) -> Result<(), String> { self.reached += 1; Ok(()) }
    fn release(&mut self, _k: ResourceKind, _i: u64) {}
    fn release_all(&mut self) {}
    fn live_resources(&self) -> u64 { 0 }
}

pub const COMPUTE_WGSL: &str = "@group(0) @binding(0) var<storage, read_write> data: array<u32>;\n\
@compute @workgroup_size(64) fn iota_u32(@builtin(global_invocation_id) id: vec3<u32>) { data[id.x] = id.x; }\n\
@compute @workgroup_size(64) fn double_u32(@builtin(global_invocation_id) id: vec3<u32>) { data[id.x] = data[id.x] * 2u; }\n";

pub const RENDER_WGSL: &str = "@vertex fn vs_main() -> @builtin(position) vec4<f32> { return vec4<f32>(0.0); }\n\
@fragment fn fs_main() -> @location(0) vec4<f32> { return vec4<f32>(1.0); }\n";

pub fn u32s(bytes: &[u8]) -> Vec<u32> {
    bytes.chunks(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect()
}

/// Bounds-guarded doubling: safe to dispatch more threads than elements on any real GPU, whose out-of-range
/// access policy (clamp or discard) is unspecified.
pub const GUARDED_WGSL: &str = "@group(0) @binding(0) var<storage, read_write> data: array<u32>;\n\
@compute @workgroup_size(64) fn double_guarded(@builtin(global_invocation_id) id: vec3<u32>) { if (id.x < arrayLength(&data)) { data[id.x] = data[id.x] * 2u; } }\n";

/// G3 strand step: one `StrandPoint` (a vec4<f32>, 16 bytes) per invocation, in place, bounds-guarded. Every lane is
/// ONE correctly rounded f32 operation (WGSL: `+`, `-`, `*` and negation are correctly rounded) and no product feeds a
/// sum, so no driver may fuse it into an FMA: the result is bit-exact on every conforming adapter. The inputs keep every
/// value normal (no subnormal flush, no overflow, no NaN); see `strand_points`.
pub const STRAND_WGSL: &str = "struct StrandPoint { pos: vec4<f32> }\n\
@group(0) @binding(0) var<storage, read_write> points: array<StrandPoint>;\n\
@compute @workgroup_size(64) fn strand_step(@builtin(global_invocation_id) id: vec3<u32>) {\n\
    if (id.x >= arrayLength(&points)) { return; }\n\
    let p = points[id.x].pos;\n\
    points[id.x].pos = vec4<f32>(p.y + p.z, p.x * 2.0, -p.w, p.x - p.z);\n\
}\n";

/// `n` strand points with every component normal: sign, a 23-bit mantissa and an exponent in [-20, 20] from a hash of
/// the index and lane, so lanes differ and every bit of the mantissa is exercised.
pub fn strand_points(n: u32) -> Vec<[f32; 4]> {
    (0..n)
        .map(|i| {
            let mut lanes = [0f32; 4];
            for (k, lane) in lanes.iter_mut().enumerate() {
                let h = (i.wrapping_mul(4).wrapping_add(k as u32)).wrapping_mul(2_654_435_761)
                    ^ 0x9E37_79B9;
                let h = h ^ (h >> 15);
                let sign = (h >> 31) << 31;
                let exponent = (127 - 20 + (h >> 23) % 41) << 23;
                *lane = f32::from_bits(sign | exponent | (h & 0x007F_FFFF));
            }
            lanes
        })
        .collect()
}

/// The CPU reference of `strand_step`, written independently of the fake's program.
pub fn strand_step_cpu(p: [f32; 4]) -> [f32; 4] {
    [p[1] + p[2], p[0] * 2.0, -p[3], p[0] - p[2]]
}

pub fn f32x4_bytes(points: &[[f32; 4]]) -> Vec<u8> {
    points
        .iter()
        .flat_map(|p| p.iter().flat_map(|v| v.to_le_bytes()))
        .collect()
}

/// True when the owner or CI demands a real GPU: a missing adapter is then a FAILURE, not a skip.
pub fn gpu_required() -> bool {
    matches!(
        std::env::var("WJ_REQUIRE_GPU").as_deref(),
        Ok("1") | Ok("true")
    )
}

/// The real backend on this machine, or `None` (skip) when there is no hardware adapter and no GPU is required.
/// With `WJ_REQUIRE_GPU=1` a missing adapter, or a build without the `wgpu-backend` feature, panics.
/// Built with `software-adapter-for-tests` (debug only), a machine with no hardware adapter uses its software one
/// (lavapipe in CI), so these tests run the real path there instead of skipping.
pub fn real_device() -> Option<Device> {
    #[cfg(feature = "wgpu-backend")]
    {
        #[cfg(feature = "software-adapter-for-tests")]
        let opened = Device::open_allowing_software();
        #[cfg(not(feature = "software-adapter-for-tests"))]
        let opened = Device::open();
        match opened {
            Ok(d) => Some(d),
            Err(e) => {
                assert!(
                    !gpu_required(),
                    "WJ_REQUIRE_GPU=1 but no usable GPU adapter: {}",
                    e
                );
                eprintln!("SKIP (no hardware adapter): {}", e);
                None
            }
        }
    }
    #[cfg(not(feature = "wgpu-backend"))]
    {
        assert!(
            !gpu_required(),
            "WJ_REQUIRE_GPU=1 but wj_gpu was built without the wgpu-backend feature"
        );
        None
    }
}

/// The adapter line a real-device test prints for each device it opens, so a log proves which adapter ran it.
pub fn adapter_line(d: &Device) -> String {
    let info = d.adapter_info();
    format!(
        "adapter: {} / {} / {} / {} vendor={:#x} device={:#x} f16={} f64={}",
        info.name,
        info.backend,
        info.driver,
        info.kind.name(),
        info.vendor,
        info.device,
        d.supports_shader_f16(),
        d.supports_native_f64()
    )
}

/// Print `d`'s adapter line on stderr, at line start, and hold the adapter policy: a real device must name its
/// adapter, and without the `software-adapter-for-tests` switch a CPU or software adapter fails (with the switch on a
/// GPU-less lane the adapter is software, and `open_refuses_what_only_the_test_switch_admits` holds the policy there).
pub fn report_adapter(d: &Device) {
    eprintln!("{}", adapter_line(d));
    let info = d.adapter_info();
    assert!(!info.name.is_empty() && info.backend != "fake");
    #[cfg(not(feature = "software-adapter-for-tests"))]
    wj_gpu::check_adapter(&info).unwrap();
}
