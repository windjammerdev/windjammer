//! The backend seam. Everything above this trait is shared by the fake and the real backend, so the
//! gates that run on the fake (adapter policy, readback padding, handle lifetime, validation) cover
//! the real path too. The trait holds plain data only: no GPU library type crosses it (gate G6).

use crate::formats::{Address, Cull, Filter, Format, Topology, VertexFormat};

/// Row alignment of a texture-to-buffer copy (the WebGPU rule).
pub const COPY_BYTES_PER_ROW_ALIGNMENT: u32 = 256;

/// Row stride of a texture-to-buffer copy. An `Err` (never a wrap or a panic) when the row is too wide for `u32`.
pub fn padded_bytes_per_row(width: u32, bytes_per_texel: u32) -> Result<u32, String> {
    let tight = width
        .checked_mul(bytes_per_texel)
        .ok_or_else(|| format!("a row of {} texels of {} bytes overflows u32", width, bytes_per_texel))?;
    tight
        .checked_next_multiple_of(COPY_BYTES_PER_ROW_ALIGNMENT)
        .ok_or_else(|| format!("a {} byte row cannot be padded to {} bytes without overflowing u32", tight, COPY_BYTES_PER_ROW_ALIGNMENT))
}

/// What a backend can hold and run. `Device` checks every caller-supplied size against EVERY field before a backend
/// sees it, so a backend never has to defend against an absurd size and no limit is reported but unchecked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Largest buffer, and the largest total size of one texture (all mips), in bytes.
    pub max_buffer_size: u64,
    /// Largest storage buffer: every binding binds a whole buffer, so a storage buffer past this can never be bound.
    pub max_storage_binding_size: u64,
    /// Largest uniform buffer, for the same reason.
    pub max_uniform_binding_size: u64,
    /// Largest texture width or height.
    pub max_texture_dimension: u32,
    /// Largest workgroup count of one dispatch, per axis.
    pub max_workgroups_per_dimension: u32,
    /// Largest `@workgroup_size` of a compute entry point, per axis (x, y, z).
    pub max_workgroup_size: (u32, u32, u32),
    /// Largest product x * y * z of a compute entry point's `@workgroup_size`.
    pub max_invocations_per_workgroup: u32,
    /// Bind group indexes of one pass are below this.
    pub max_bind_groups: u32,
    /// Most storage buffers one pass binds (counted over the whole pass, so it holds for every stage).
    pub max_storage_buffers_per_stage: u32,
    /// Most uniform buffers one pass binds (counted the same way).
    pub max_uniform_buffers_per_stage: u32,
}

impl Limits {
    /// The WebGPU default limits: what any conforming adapter must offer.
    pub const WEBGPU_DEFAULT: Limits = Limits {
        max_buffer_size: 256 * 1024 * 1024,
        max_storage_binding_size: 128 * 1024 * 1024,
        max_uniform_binding_size: 64 * 1024,
        max_texture_dimension: 8192,
        max_workgroups_per_dimension: 65535,
        max_workgroup_size: (256, 256, 64),
        max_invocations_per_workgroup: 256,
        max_bind_groups: 4,
        max_storage_buffers_per_stage: 8,
        max_uniform_buffers_per_stage: 12,
    };
}

/// The optional features of the device: each is true only where it is enabled on the device (or, for
/// `precise_math`, where shaders really are compiled without fast math).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Features {
    /// Half-precision floats in shaders (`enable f16;`).
    pub shader_f16: bool,
    /// Native 64-bit floats in shaders.
    pub shader_f64: bool,
    /// GPU timestamp queries.
    pub timestamp_query: bool,
    /// Shaders are compiled without fast math. False on the wgpu path until the precise-math patch lands (gate G5).
    pub precise_math: bool,
}

impl Features {
    /// No optional feature: what any conforming adapter offers.
    pub const NONE: Features = Features {
        shader_f16: false,
        shader_f64: false,
        timestamp_query: false,
        precise_math: false,
    };
}

/// The adapter a device runs on. Software adapters are recognized by `device_type` and by `vendor_id` / `device_id`,
/// with the name only as a second layer (gate G2).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdapterInfo {
    pub name: String,
    /// "metal" | "vulkan" | "dx12" | "fake"
    pub backend: String,
    /// driver and driver_info joined
    pub driver: String,
    /// "discrete" | "integrated" | "virtual" | "cpu" | "other"
    pub device_type: String,
    /// Vendor id as the driver reports it (Vulkan `vendorID`, D3D12 `VendorId`): a PCI vendor id, or a Khronos-registered
    /// one such as Mesa's 0x10005; 0 when the backend has none.
    pub vendor_id: u32,
    /// Device id as the driver reports it (Vulkan `deviceID`, D3D12 `DeviceId`); 0 when the backend has none.
    pub device_id: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BufferKind {
    Storage,
    Uniform,
    Index,
    Vertex,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResourceKind {
    Buffer,
    Texture,
    Shader,
    ComputePipeline,
    RenderPipeline,
    Sampler,
}

#[derive(Clone, Debug)]
pub struct TextureDesc {
    pub width: u32,
    pub height: u32,
    pub mips: u32,
    pub format: Format,
    pub render_target: bool,
}

/// Size of one mip level, at least 1x1. `mip` past 31 reads as 1x1 rather than overflowing the shift.
pub fn mip_size(desc: &TextureDesc, mip: u32) -> (u32, u32) {
    let level = |v: u32| v.checked_shr(mip).unwrap_or(0).max(1);
    (level(desc.width), level(desc.height))
}

/// Bytes of one mip level, checked: a texture the size of `u32::MAX` squared is an `Err`, not a wrapped length.
pub fn mip_bytes(desc: &TextureDesc, mip: u32) -> Result<u64, String> {
    let (w, h) = mip_size(desc, mip);
    (w as u64)
        .checked_mul(h as u64)
        .and_then(|texels| texels.checked_mul(desc.format.bytes_per_texel() as u64))
        .ok_or_else(|| format!("mip {} of a {}x{} texture overflows u64 bytes", mip, desc.width, desc.height))
}

/// Bytes of the whole mip chain, checked.
pub fn texture_total_bytes(desc: &TextureDesc) -> Result<u64, String> {
    let mut total: u64 = 0;
    for m in 0..desc.mips {
        total = total
            .checked_add(mip_bytes(desc, m)?)
            .ok_or_else(|| format!("a {}x{} texture with {} mips overflows u64 bytes", desc.width, desc.height, desc.mips))?;
    }
    Ok(total)
}

/// A render pipeline as the backend builds it: formats parsed, the shader resolved to its backend id.
#[derive(Clone, Debug)]
pub struct RenderPipelineSpec {
    pub shader: u64,
    pub vs: String,
    pub fs: String,
    pub vertex_layout: Vec<VertexFormat>,
    pub colors: Vec<Format>,
    pub depth: Option<Format>,
    pub topology: Topology,
    pub cull: Cull,
}

#[derive(Clone, Debug)]
pub enum BindTarget {
    Buffer(u64),
    Texture(u64),
    Sampler(u64),
}

#[derive(Clone, Debug)]
pub struct BindEntry {
    pub group: u32,
    pub binding: u32,
    pub target: BindTarget,
}

#[derive(Clone, Debug)]
pub struct ColorAttachment {
    pub texture: u64,
    pub clear: Vec<f64>,
}

#[derive(Clone, Debug)]
pub struct DrawCall {
    pub vertex_buffer: u64,
    pub index_buffer: u64,
    pub index_count: u32,
    pub instances: u32,
}

#[derive(Clone, Debug)]
pub enum PassKind {
    Render { pipeline: u64 },
    Compute { pipeline: u64 },
}

/// A whole pass, stateless: everything travels with it (as in the engine's `DispatchDesc`).
#[derive(Clone, Debug)]
pub struct PassDesc {
    pub kind: PassKind,
    pub binds: Vec<BindEntry>,
    pub colors: Vec<ColorAttachment>,
    pub depth: Option<(u64, f32)>,
    pub draws: Vec<DrawCall>,
    pub dispatches: Vec<[u32; 3]>,
}

/// A texture copied out the way the GPU does it: rows padded to `COPY_BYTES_PER_ROW_ALIGNMENT`.
#[derive(Clone, Debug)]
pub struct PaddedImage {
    pub data: Vec<u8>,
    pub bytes_per_row: u32,
    pub width: u32,
    pub height: u32,
}

pub trait Backend: Send {
    fn info(&self) -> AdapterInfo;
    /// The limits `Device` enforces on every size a caller supplies.
    fn limits(&self) -> Limits;
    /// The optional features enabled on the device.
    fn features(&self) -> Features;

    fn create_buffer(&mut self, kind: BufferKind, size: u64) -> Result<u64, String>;
    fn write_buffer(&mut self, id: u64, offset: u64, data: &[u8]) -> Result<(), String>;
    fn read_buffer(&mut self, id: u64, offset: u64, len: u64) -> Result<Vec<u8>, String>;

    fn create_texture(&mut self, desc: &TextureDesc) -> Result<u64, String>;
    /// `data` is tight rows of exactly the mip's size.
    fn write_texture(&mut self, id: u64, mip: u32, data: &[u8]) -> Result<(), String>;
    fn read_texture_padded(&mut self, id: u64, mip: u32) -> Result<PaddedImage, String>;

    fn create_shader(&mut self, wgsl: &str) -> Result<u64, String>;
    fn create_compute_pipeline(&mut self, shader: u64, entry: &str) -> Result<u64, String>;
    fn create_render_pipeline(&mut self, desc: &RenderPipelineSpec) -> Result<u64, String>;
    fn create_sampler(&mut self, filter: Filter, address: Address) -> Result<u64, String>;

    /// Runs the pass and waits for it to finish.
    fn submit(&mut self, pass: &PassDesc) -> Result<(), String>;

    fn release(&mut self, kind: ResourceKind, id: u64);
    fn release_all(&mut self);
    fn live_resources(&self) -> u64;
}
