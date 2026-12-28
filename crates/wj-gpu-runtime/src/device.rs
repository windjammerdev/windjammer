//! The public device: validated, handle-based, backend-agnostic.
//!
//! Handle lifetime (the resident-handle gate): a `Handle` is a plain value, the serial of the device that issued it plus
//! a slot index and a generation. Every use checks all three (and the resource kind): a handle from another device, a
//! forged one and a stale one are each an `Err`, never another resource's data. `release` frees the backend resource
//! and bumps the generation. A slot whose generation would pass `u32::MAX` is retired, never reused, so
//! a wrapped generation can not resurrect an old handle. Dropping the `Device` releases everything.
//!
//! Every size a caller supplies is checked here, with checked arithmetic and against the backend's `Limits`,
//! before a backend sees it: both backends inherit the checks and no caller input can panic.

use crate::adapter::check_adapter;
use crate::backend::*;
use crate::formats::*;
use crate::readback::strip_row_padding;
use crate::wgsl_scan::workgroup_size;
use std::sync::atomic::{AtomicU32, Ordering};

/// A resource of one `Device`, by value. Copying it does not copy the resource; `Device::release` frees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Handle {
    /// Serial of the device that issued it (process-wide, never reused).
    pub device: u32,
    pub index: u32,
    pub generation: u32,
}

/// The next device serial of this process. Serials start at 1, so a zeroed handle never names a device.
static NEXT_DEVICE: AtomicU32 = AtomicU32::new(1);

/// Take the next serial from `counter`: an `Err` once the serials are spent, never a wrap that would let two devices
/// share one (and accept each other's handles).
fn take_serial(counter: &AtomicU32) -> Result<u32, String> {
    let mut current = counter.load(Ordering::Relaxed);
    loop {
        let next = current.checked_add(1).ok_or_else(|| {
            "device serials exhausted: this process has opened u32::MAX devices".to_string()
        })?;
        match counter.compare_exchange_weak(current, next, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => return Ok(current),
            Err(seen) => current = seen,
        }
    }
}

struct Slot {
    generation: u32,
    live: Option<(ResourceKind, u64)>,
    /// Texture facts the device needs after creation (size is checked here, not in the backend).
    tex: Option<TextureDesc>,
    buf_size: u64,
    /// Kind of a buffer (storage buffers count against `max_storage_buffers_per_stage`).
    buf_kind: Option<BufferKind>,
    /// Source of a shader, read for the workgroup-size limits of its compute entry points.
    wgsl: Option<String>,
}

/// What a slot holds besides the backend resource.
#[derive(Default)]
struct Extra {
    tex: Option<TextureDesc>,
    buf_size: u64,
    buf_kind: Option<BufferKind>,
    wgsl: Option<String>,
}

pub struct Device {
    backend: Box<dyn Backend>,
    /// This device's serial: every handle it issues carries it.
    serial: u32,
    limits: Limits,
    slots: Vec<Slot>,
    free: Vec<u32>,
    /// Most slots this device will create (handle indexes are `u32`); a field so a test can exhaust it.
    slot_limit: usize,
}

/// Debug builds only: what the real backend has done to the driver's device lifecycle in this process.
#[cfg(all(feature = "wgpu-backend", debug_assertions))]
#[doc(hidden)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LifecycleCounters {
    /// GPU-library instances created. The instance is process-wide, so this is 0 or 1.
    pub instances_created: u64,
    /// Devices created and devices destroyed. Equal once every `Device` is dropped.
    pub devices_created: u64,
    pub devices_destroyed: u64,
    /// Device creations and destructions (and adapter enumerations) that ran without the lifecycle lock. Always 0.
    pub outside_lock: u64,
}

/// One render pass in plain terms. `colors` is (texture, clear rgba); `depth` is (texture, clear).
pub struct RenderPassSpec<'a> {
    pub pipeline: Handle,
    pub binds: &'a [(u32, u32, Handle)],
    pub colors: &'a [(Handle, [f64; 4])],
    pub depth: Option<(Handle, f32)>,
    /// (vertex buffer, index buffer, index count, instances)
    pub draws: &'a [(Handle, Handle, u32, u32)],
}

impl Device {
    /// Open a device on a backend. A software adapter is refused here (gate G2).
    pub fn new(backend: Box<dyn Backend>) -> Result<Device, String> {
        check_adapter(&backend.info())?;
        Device::with_backend(backend)
    }

    /// A device on `backend` with no adapter check: only `new` (after the check) and the test switch call it.
    fn with_backend(backend: Box<dyn Backend>) -> Result<Device, String> {
        let limits = backend.limits();
        let serial = take_serial(&NEXT_DEVICE)?;
        Ok(Device {
            backend,
            serial,
            limits,
            slots: Vec::new(),
            free: Vec::new(),
            slot_limit: u32::MAX as usize,
        })
    }

    /// Open the best hardware GPU on this machine (gate G2: a software adapter is an `Err`).
    #[cfg(feature = "wgpu-backend")]
    pub fn open() -> Result<Device, String> {
        Device::new(Box::new(crate::wgpu_backend::WgpuBackend::open()?))
    }

    /// Test switch, feature `software-adapter-for-tests` (debug builds only: a release build with the feature does not
    /// compile). Like `open`, but a machine with no hardware adapter gets its software one (lavapipe, WARP), so CI runs
    /// the real wgpu path on a GPU-less lane. Hardware is still preferred, and `open` never admits software.
    #[cfg(feature = "software-adapter-for-tests")]
    #[doc(hidden)]
    pub fn open_allowing_software() -> Result<Device, String> {
        Device::with_backend(Box::new(
            crate::wgpu_backend::WgpuBackend::open_allowing_software()?,
        ))
    }

    /// Debug builds only: process-wide counts kept by the real backend's device lifecycle (see `LifecycleCounters`).
    /// Read by `tests/real_lifecycle.rs`; plain integers, so no GPU-library type crosses the API (gate G6).
    #[cfg(all(feature = "wgpu-backend", debug_assertions))]
    #[doc(hidden)]
    pub fn lifecycle_counters() -> LifecycleCounters {
        crate::wgpu_backend::lifecycle_counters()
    }

    /// The adapter this device runs on.
    pub fn adapter_info(&self) -> AdapterInfo {
        self.backend.info()
    }

    /// The limits this device enforces: every field is checked before a backend sees a request.
    pub fn limits(&self) -> Limits {
        self.limits
    }

    /// The optional features enabled on this device.
    pub fn features(&self) -> Features {
        self.backend.features()
    }

    /// Number of live resources the backend holds (for the lifetime gate).
    pub fn live_resources(&self) -> u64 {
        self.backend.live_resources()
    }

    /// Hand out a handle for a backend resource. When no handle can be issued the backend resource is
    /// released again and the caller gets an `Err`.
    fn alloc(&mut self, kind: ResourceKind, id: u64, extra: Extra) -> Result<Handle, String> {
        let Extra {
            tex,
            buf_size,
            buf_kind,
            wgsl,
        } = extra;
        if let Some(index) = self.free.pop() {
            let slot = &mut self.slots[index as usize];
            slot.live = Some((kind, id));
            slot.tex = tex;
            slot.buf_size = buf_size;
            slot.buf_kind = buf_kind;
            slot.wgsl = wgsl;
            return Ok(Handle {
                device: self.serial,
                index,
                generation: slot.generation,
            });
        }
        let index = match u32::try_from(self.slots.len()) {
            Ok(i) if self.slots.len() < self.slot_limit => i,
            _ => {
                self.backend.release(kind, id);
                return Err("handle space exhausted: this device has issued every handle it can".to_string());
            }
        };
        self.slots.push(Slot {
            generation: 0,
            live: Some((kind, id)),
            tex,
            buf_size,
            buf_kind,
            wgsl,
        });
        Ok(Handle {
            device: self.serial,
            index,
            generation: 0,
        })
    }

    /// The slot `h` names on this device: an `Err` for a handle of another device or one past the slots issued.
    fn slot(&self, h: Handle) -> Result<&Slot, String> {
        if h.device != self.serial {
            return Err(format!(
                "handle belongs to another device (device {}, this is device {})",
                h.device, self.serial
            ));
        }
        self.slots
            .get(h.index as usize)
            .ok_or_else(|| "handle does not name a resource of this device".to_string())
    }

    fn resolve(&self, h: Handle, want: ResourceKind) -> Result<u64, String> {
        let slot = self.slot(h)?;
        if slot.generation != h.generation {
            return Err("stale handle: the resource was released".to_string());
        }
        match slot.live {
            Some((kind, id)) if kind == want => Ok(id),
            Some((kind, _)) => Err(format!("handle is a {:?}, expected a {:?}", kind, want)),
            None => Err("stale handle: the resource was released".to_string()),
        }
    }

    /// Free a resource. Releasing twice is an `Err`, not a crash.
    pub fn release(&mut self, h: Handle) -> Result<(), String> {
        self.slot(h)?;
        let slot = &mut self.slots[h.index as usize];
        if slot.generation != h.generation || slot.live.is_none() {
            return Err("handle already released".to_string());
        }
        let (kind, id) = slot.live.take().unwrap();
        slot.tex = None;
        slot.wgsl = None;
        // A slot at the last generation is retired (never pushed on the free list): wrapping would let
        // a stale handle with generation 0 reach whatever the slot holds next.
        if let Some(next) = slot.generation.checked_add(1) {
            slot.generation = next;
            self.free.push(h.index);
        }
        self.backend.release(kind, id);
        Ok(())
    }

    pub fn create_buffer(&mut self, kind: &str, size: u64) -> Result<Handle, String> {
        let kind = match kind {
            "storage" => BufferKind::Storage,
            "uniform" => BufferKind::Uniform,
            "index" => BufferKind::Index,
            "vertex" => BufferKind::Vertex,
            other => return Err(format!("unknown buffer kind `{}`; accepted: storage, uniform, index, vertex", other)),
        };
        if size == 0 {
            return Err("buffer size must be greater than zero".to_string());
        }
        if size > self.limits.max_buffer_size {
            return Err(format!("buffer of {} bytes exceeds the {} byte limit", size, self.limits.max_buffer_size));
        }
        // Bindings bind whole buffers, so a storage buffer past the binding limit could never be used.
        if kind == BufferKind::Storage && size > self.limits.max_storage_binding_size {
            return Err(format!(
                "storage buffer of {} bytes exceeds the {} byte storage binding limit",
                size, self.limits.max_storage_binding_size
            ));
        }
        if kind == BufferKind::Uniform && size > self.limits.max_uniform_binding_size {
            return Err(format!(
                "uniform buffer of {} bytes exceeds the {} byte uniform binding limit",
                size, self.limits.max_uniform_binding_size
            ));
        }
        let id = self.backend.create_buffer(kind, size)?;
        self.alloc(
            ResourceKind::Buffer,
            id,
            Extra {
                buf_size: size,
                buf_kind: Some(kind),
                ..Extra::default()
            },
        )
    }

    /// `offset + len` must not overflow and must lie inside the buffer's stored size.
    fn check_range(&self, h: Handle, offset: u64, len: u64, verb: &str) -> Result<(), String> {
        let size = self.slots[h.index as usize].buf_size;
        let end = offset
            .checked_add(len)
            .ok_or_else(|| format!("{} of {} bytes at offset {} overflows u64", verb, len, offset))?;
        if end > size {
            return Err(format!("{} of {} bytes at offset {} overruns a {} byte buffer", verb, len, offset, size));
        }
        Ok(())
    }

    pub fn write_buffer(&mut self, h: Handle, offset: u64, data: &[u8]) -> Result<(), String> {
        let id = self.resolve(h, ResourceKind::Buffer)?;
        self.check_range(h, offset, data.len() as u64, "write")?;
        self.backend.write_buffer(id, offset, data)
    }

    pub fn read_buffer(&mut self, h: Handle, offset: u64, len: u64) -> Result<Vec<u8>, String> {
        let id = self.resolve(h, ResourceKind::Buffer)?;
        self.check_range(h, offset, len, "read")?;
        self.backend.read_buffer(id, offset, len)
    }

    pub fn create_texture(&mut self, width: u32, height: u32, mips: u32, format: &str, render_target: bool) -> Result<Handle, String> {
        let format = Format::parse(format)?;
        let desc = TextureDesc { width, height, mips, format, render_target };
        self.check_texture(&desc)?;
        let id = self.backend.create_texture(&desc)?;
        self.alloc(
            ResourceKind::Texture,
            id,
            Extra {
                tex: Some(desc),
                ..Extra::default()
            },
        )
    }

    /// Dimensions, mip count and total bytes, against the backend's limits and without overflow.
    fn check_texture(&self, desc: &TextureDesc) -> Result<(), String> {
        if desc.width == 0 || desc.height == 0 {
            return Err("texture width and height must be greater than zero".to_string());
        }
        if desc.mips == 0 {
            return Err("texture needs at least one mip level".to_string());
        }
        let max_dim = self.limits.max_texture_dimension;
        if desc.width > max_dim || desc.height > max_dim {
            return Err(format!("texture {}x{} exceeds the {} texel dimension limit", desc.width, desc.height, max_dim));
        }
        let max_mips = u32::BITS - desc.width.max(desc.height).leading_zeros();
        if desc.mips > max_mips {
            return Err(format!("{} mip levels exceed the {} a {}x{} texture has", desc.mips, max_mips, desc.width, desc.height));
        }
        let total = texture_total_bytes(desc)?;
        if total > self.limits.max_buffer_size {
            return Err(format!("texture of {} bytes exceeds the {} byte limit", total, self.limits.max_buffer_size));
        }
        Ok(())
    }

    fn texture_desc(&self, h: Handle) -> Result<TextureDesc, String> {
        self.resolve(h, ResourceKind::Texture)?;
        Ok(self.slots[h.index as usize].tex.clone().unwrap())
    }

    pub fn write_texture(&mut self, h: Handle, mip: u32, data: &[u8]) -> Result<(), String> {
        let id = self.resolve(h, ResourceKind::Texture)?;
        let desc = self.texture_desc(h)?;
        if mip >= desc.mips {
            return Err(format!("mip {} is out of range (texture has {})", mip, desc.mips));
        }
        let want = mip_bytes(&desc, mip)?;
        if data.len() as u64 != want {
            return Err(format!("texture write of {} bytes does not match the {} bytes of mip {}", data.len(), want, mip));
        }
        self.backend.write_texture(id, mip, data)
    }

    /// Tight rows (no GPU row padding) of one mip level (gate G4).
    pub fn read_texture(&mut self, h: Handle, mip: u32) -> Result<Vec<u8>, String> {
        let desc = self.texture_desc(h)?;
        let id = self.resolve(h, ResourceKind::Texture)?;
        if mip >= desc.mips {
            return Err(format!("mip {} is out of range (texture has {})", mip, desc.mips));
        }
        let img = self.backend.read_texture_padded(id, mip)?;
        strip_row_padding(&img, desc.format.bytes_per_texel())
    }

    pub fn create_shader(&mut self, wgsl: &str) -> Result<Handle, String> {
        let id = self.backend.create_shader(wgsl)?;
        self.alloc(
            ResourceKind::Shader,
            id,
            Extra {
                wgsl: Some(wgsl.to_string()),
                ..Extra::default()
            },
        )
    }

    pub fn create_compute_pipeline(&mut self, shader: Handle, entry: &str) -> Result<Handle, String> {
        let sid = self.resolve(shader, ResourceKind::Shader)?;
        let src = self.slots[shader.index as usize]
            .wgsl
            .as_deref()
            .unwrap_or("");
        if let Some(size) = workgroup_size(src, entry)? {
            self.check_workgroup_size(entry, size)?;
        }
        let id = self.backend.create_compute_pipeline(sid, entry)?;
        self.alloc(ResourceKind::ComputePipeline, id, Extra::default())
    }

    /// A compute entry point's `@workgroup_size` against the per-axis and the per-workgroup invocation limits.
    fn check_workgroup_size(&self, entry: &str, (x, y, z): (u32, u32, u32)) -> Result<(), String> {
        let (mx, my, mz) = self.limits.max_workgroup_size;
        if x == 0 || y == 0 || z == 0 {
            return Err(format!(
                "entry point `{}`: workgroup size ({}, {}, {}) has a zero axis",
                entry, x, y, z
            ));
        }
        if x > mx || y > my || z > mz {
            return Err(format!(
                "entry point `{}`: workgroup size ({}, {}, {}) exceeds the per-axis limit ({}, {}, {})",
                entry, x, y, z, mx, my, mz
            ));
        }
        let invocations = (x as u64) * (y as u64) * (z as u64);
        if invocations > self.limits.max_invocations_per_workgroup as u64 {
            return Err(format!(
                "entry point `{}`: workgroup size ({}, {}, {}) is {} invocations, over the {} per-workgroup limit",
                entry, x, y, z, invocations, self.limits.max_invocations_per_workgroup
            ));
        }
        Ok(())
    }

    /// `vertex_layout` like "float32x3,float32x2"; `color_formats` like "rgba8unorm,r32uint".
    #[allow(clippy::too_many_arguments)]
    pub fn create_render_pipeline(
        &mut self,
        shader: Handle,
        vs: &str,
        fs: &str,
        vertex_layout: &str,
        color_formats: &str,
        depth_format: &str,
        topology: &str,
        cull: &str,
    ) -> Result<Handle, String> {
        let sid = self.resolve(shader, ResourceKind::Shader)?;
        let mut colors = Vec::new();
        for part in color_formats.split(',') {
            if part.trim().is_empty() {
                continue;
            }
            colors.push(Format::parse(part.trim())?);
        }
        let depth = if depth_format.is_empty() {
            None
        } else {
            let f = Format::parse(depth_format)?;
            if !f.is_depth() {
                return Err(format!("`{}` is not a depth format", depth_format));
            }
            Some(f)
        };
        let desc = RenderPipelineDesc {
            shader: sid,
            vs: vs.to_string(),
            fs: fs.to_string(),
            vertex_layout: parse_vertex_layout(vertex_layout)?,
            colors,
            depth,
            topology: Topology::parse(topology)?,
            cull: Cull::parse(cull)?,
        };
        let id = self.backend.create_render_pipeline(&desc)?;
        self.alloc(ResourceKind::RenderPipeline, id, Extra::default())
    }

    fn resolve_binds(&self, binds: &[(u32, u32, Handle)]) -> Result<Vec<BindEntry>, String> {
        let mut out = Vec::new();
        let (mut storage, mut uniform) = (0u32, 0u32);
        for (group, binding, h) in binds {
            if *group >= self.limits.max_bind_groups {
                return Err(format!(
                    "binding ({},{}) uses bind group {}, past the {} bind group limit",
                    group, binding, group, self.limits.max_bind_groups
                ));
            }
            let slot = self
                .slot(*h)
                .map_err(|e| format!("binding ({},{}): {}", group, binding, e))?;
            let target = match slot.live {
                Some((ResourceKind::Buffer, id)) if slot.generation == h.generation => BindTarget::Buffer(id),
                Some((ResourceKind::Texture, id)) if slot.generation == h.generation => BindTarget::Texture(id),
                _ => return Err(format!("binding ({},{}) names a released or non-bindable handle", group, binding)),
            };
            match slot.buf_kind {
                Some(BufferKind::Storage) => storage += 1,
                Some(BufferKind::Uniform) => uniform += 1,
                _ => {}
            }
            out.push(BindEntry { group: *group, binding: *binding, target });
        }
        if storage > self.limits.max_storage_buffers_per_stage {
            return Err(format!(
                "pass binds {} storage buffers, over the {} storage buffers per stage limit",
                storage, self.limits.max_storage_buffers_per_stage
            ));
        }
        if uniform > self.limits.max_uniform_buffers_per_stage {
            return Err(format!(
                "pass binds {} uniform buffers, over the {} uniform buffers per stage limit",
                uniform, self.limits.max_uniform_buffers_per_stage
            ));
        }
        Ok(out)
    }

    /// Run a compute pass and wait for it. Each dispatch is [x, y, z] workgroups.
    pub fn dispatch(&mut self, pipeline: Handle, binds: &[(u32, u32, Handle)], groups: [u32; 3]) -> Result<(), String> {
        let pid = self.resolve(pipeline, ResourceKind::ComputePipeline)?;
        if groups.contains(&0) {
            return Err("dispatch workgroup counts must be greater than zero".to_string());
        }
        let max = self.limits.max_workgroups_per_dimension;
        if groups.iter().any(|g| *g > max) {
            return Err(format!("dispatch of {:?} workgroups exceeds the {} per-axis limit", groups, max));
        }
        let pass = PassDesc {
            kind: PassKind::Compute { pipeline: pid },
            binds: self.resolve_binds(binds)?,
            colors: Vec::new(),
            depth: None,
            draws: Vec::new(),
            dispatches: vec![groups],
        };
        self.backend.submit(&pass)
    }

    /// Run a render pass and wait for it.
    pub fn render(&mut self, spec: &RenderPassSpec) -> Result<(), String> {
        let pid = self.resolve(spec.pipeline, ResourceKind::RenderPipeline)?;
        let mut colors = Vec::new();
        for (h, clear) in spec.colors {
            let desc = self.texture_desc(*h)?;
            if !desc.render_target {
                return Err("color target texture was not created as a render target".to_string());
            }
            colors.push(ColorTarget { texture: self.resolve(*h, ResourceKind::Texture)?, clear: clear.to_vec() });
        }
        let depth = match spec.depth {
            Some((h, v)) => {
                let desc = self.texture_desc(h)?;
                if !desc.format.is_depth() {
                    return Err("depth target texture does not have a depth format".to_string());
                }
                Some((self.resolve(h, ResourceKind::Texture)?, v))
            }
            None => None,
        };
        let mut draws = Vec::new();
        for (vb, ib, n, inst) in spec.draws {
            draws.push(Draw {
                vertex_buffer: self.resolve(*vb, ResourceKind::Buffer)?,
                index_buffer: self.resolve(*ib, ResourceKind::Buffer)?,
                index_count: *n,
                instances: *inst,
            });
        }
        let pass = PassDesc {
            kind: PassKind::Render { pipeline: pid },
            binds: self.resolve_binds(spec.binds)?,
            colors,
            depth,
            draws,
            dispatches: Vec::new(),
        };
        self.backend.submit(&pass)
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        self.backend.release_all();
    }
}

#[cfg(test)]
mod tests {
    //! Handle-space limits that would take 2^32 operations to reach through the public API.
    use super::*;
    use crate::fake::FakeBackend;

    fn device() -> Device {
        Device::new(Box::new(FakeBackend::hardware())).unwrap()
    }

    #[test]
    fn a_slot_at_the_last_generation_is_retired_not_wrapped() {
        let mut d = device();
        let first = d.create_buffer("storage", 8).unwrap();
        d.slots[first.index as usize].generation = u32::MAX;
        let last = Handle {
            generation: u32::MAX,
            ..first
        };
        d.release(last).unwrap();
        // The retired slot is not reused: the next buffer gets a new index, and both stale copies stay stale.
        let next = d.create_buffer("storage", 8).unwrap();
        assert_ne!(next.index, first.index, "a retired slot must never be handed out again");
        assert!(d.read_buffer(last, 0, 1).unwrap_err().contains("stale"));
        assert!(d.read_buffer(first, 0, 1).unwrap_err().contains("stale"));
        assert!(d.release(last).is_err());
    }

    #[test]
    fn handle_exhaustion_is_an_error_and_frees_the_backend_resource() {
        let mut d = device();
        d.slot_limit = 2;
        d.create_buffer("storage", 8).unwrap();
        d.create_buffer("storage", 8).unwrap();
        let err = d.create_buffer("storage", 8).unwrap_err();
        assert!(err.contains("handle space exhausted"), "{}", err);
        assert_eq!(d.live_resources(), 2, "the resource behind the refused handle must not leak");
    }

    #[test]
    fn device_serials_are_an_error_when_spent_never_a_wrap() {
        let counter = AtomicU32::new(u32::MAX - 1);
        assert_eq!(take_serial(&counter).unwrap(), u32::MAX - 1);
        let err = take_serial(&counter).unwrap_err();
        assert!(err.contains("device serials exhausted"), "{}", err);
        assert!(
            take_serial(&counter).is_err(),
            "a spent counter stays spent"
        );
        assert_eq!(
            counter.load(Ordering::Relaxed),
            u32::MAX,
            "the counter never wraps back to a used serial"
        );
    }

    #[test]
    fn two_devices_get_distinct_nonzero_serials() {
        let (a, b) = (device(), device());
        assert_ne!(a.serial, 0);
        assert_ne!(a.serial, b.serial);
    }
}
