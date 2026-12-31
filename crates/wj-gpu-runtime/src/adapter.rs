//! Adapter policy (gate G2): software adapters are refused, hardware is preferred. A software adapter is recognized
//! in three layers, in order: its device type (cpu), its vendor and device ids, and as a second layer the names of
//! known software rasterizers in its name or driver string. Mesa's software rasterizers (llvmpipe, lavapipe) are not
//! in the id table: they report Vulkan's Mesa vendor id 0x10005 with device 0, which Mesa's hardware drivers such as
//! Honeykrisp (Apple Silicon) report too. They are refused by their cpu type and their llvmpipe name.

use crate::backend::{AdapterInfo, DeviceKind};

/// `(vendor, device, what)`: the vendor and device ids of software adapters, as the driver reports them (Vulkan
/// `vendorID` / `deviceID`, D3D12 `VendorId` / `DeviceId`; a PCI id or a Khronos-registered vendor id). Only exact
/// pairs that no hardware reports.
const SOFTWARE_IDS: [(u32, u32, &str); 2] = [
    (0x1AE0, 0xC0DE, "swiftshader"),
    (0x1414, 0x8C, "warp, the microsoft basic render driver"),
];

/// Lower-case fragments of the names and drivers of software rasterizers.
const SOFTWARE_MARKERS: [&str; 5] =
    ["llvmpipe", "lavapipe", "swiftshader", "warp", "microsoft basic render driver"];

/// `Err` naming the adapter when it is a CPU adapter, has the vendor and device ids of a software adapter, or is a known software
/// driver by name.
pub fn check_adapter(info: &AdapterInfo) -> Result<(), String> {
    if info.kind == DeviceKind::Cpu {
        return Err(refusal(info, "its device type is cpu"));
    }
    for (vendor, device, what) in SOFTWARE_IDS.iter() {
        if info.vendor == *vendor && info.device == *device {
            return Err(refusal(
                info,
                &format!("its vendor and device ids are those of {}", what),
            ));
        }
    }
    let name = info.name.to_lowercase();
    let driver = info.driver.to_lowercase();
    for marker in SOFTWARE_MARKERS.iter() {
        if name.contains(marker) || driver.contains(marker) {
            return Err(refusal(info, &format!("it is a software driver ({})", marker)));
        }
    }
    Ok(())
}

fn refusal(info: &AdapterInfo, why: &str) -> String {
    format!(
        "refusing software adapter \"{}\" (backend {}, driver \"{}\", type {}, vendor {:#06x}, device {:#06x}): {}; \
         wj_gpu needs a hardware GPU (llvmpipe, lavapipe, SwiftShader and WARP are refused)",
        info.name,
        info.backend,
        info.driver,
        info.kind.name(),
        info.vendor,
        info.device,
        why
    )
}

fn rank(kind: DeviceKind) -> u32 {
    match kind {
        DeviceKind::Discrete => 0,
        DeviceKind::Integrated => 1,
        DeviceKind::Virtual => 2,
        _ => 3,
    }
}

/// Test switch only (feature `software-adapter-for-tests`, debug builds): the best hardware adapter when there is
/// one, else the best-ranked software one. Only `Device::open_allowing_software` reaches it; `Device::open` never does.
#[cfg(feature = "software-adapter-for-tests")]
pub(crate) fn pick_adapter_allowing_software(infos: &[AdapterInfo]) -> Result<usize, String> {
    pick_adapter(infos).or_else(|refused| {
        (0..infos.len())
            .min_by_key(|i| rank(infos[*i].kind))
            .ok_or(refused)
    })
}

/// Index of the best acceptable adapter: discrete, then integrated, then virtual.
/// When every adapter is refused the `Err` lists each refusal.
pub fn pick_adapter(infos: &[AdapterInfo]) -> Result<usize, String> {
    let mut best: Option<(u32, usize)> = None;
    let mut refused: Vec<String> = Vec::new();
    for (i, info) in infos.iter().enumerate() {
        match check_adapter(info) {
            Ok(()) => {
                let r = rank(info.kind);
                if best.map(|(br, _)| r < br).unwrap_or(true) {
                    best = Some((r, i));
                }
            }
            Err(e) => refused.push(e),
        }
    }
    match best {
        Some((_, i)) => Ok(i),
        None if refused.is_empty() => Err("no GPU adapter found".to_string()),
        None => Err(format!("no hardware GPU adapter found. {}", refused.join(" | "))),
    }
}
