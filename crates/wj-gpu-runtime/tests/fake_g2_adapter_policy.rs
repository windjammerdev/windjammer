//! Fake-level G2: the adapter policy over synthetic adapter descriptions. The design gate G2 (a lavapipe-only
//! Linux CI host: `Device::open` is `Err`) is still OPEN until the wgpu backend is wired; see VERIFY.md.
mod common;
use common::{info, info_ids};
use wj_gpu::{check_adapter, pick_adapter, AdapterInfo, Device, DeviceKind};

#[test]
fn software_drivers_are_refused_by_name() {
    for name in ["llvmpipe (LLVM 17.0.6, 256 bits)", "Lavapipe", "SwiftShader Device", "Microsoft Basic Render Driver", "Microsoft WARP"] {
        let err = check_adapter(&info(name, "", DeviceKind::Other)).unwrap_err();
        assert!(err.contains("refusing software adapter"), "{}: {}", name, err);
        assert!(err.contains(name), "error names the adapter: {}", err);
    }
}

#[test]
fn cpu_type_is_refused_even_with_an_innocent_name() {
    let err = check_adapter(&info("Totally Fine GPU", "", DeviceKind::Cpu)).unwrap_err();
    assert!(err.contains("cpu"), "{}", err);
}

/// The ids layer: an adapter whose name, driver and type all look innocent is refused by its vendor and device ids
/// alone. SwiftShader reports Google 0x1AE0 / 0xC0DE; WARP and the Microsoft Basic Render Driver report 0x1414 / 0x8C.
/// Mesa's 0x10005 is not refused by ids (see `honeykrisp_with_lavapipes_ids_is_admitted`).
#[test]
fn software_is_refused_by_vendor_and_device_ids_alone() {
    for (vendor, device, what) in [(0x1AE0, 0xC0DE, "swiftshader"), (0x1414, 0x8C, "warp")] {
        for kind in [
            DeviceKind::Discrete,
            DeviceKind::Integrated,
            DeviceKind::Other,
        ] {
            let err = check_adapter(&info_ids(kind, vendor, device)).expect_err(&format!(
                "{:#x}/{:#x} ({}) as {} was admitted",
                vendor,
                device,
                what,
                kind.name()
            ));
            assert!(
                err.contains("refusing software adapter")
                    && err.contains(&format!("vendor {:#06x}, device {:#06x}", vendor, device)),
                "the refusal names the ids: {}",
                err
            );
            assert!(
                err.contains(what),
                "the refusal says which software adapter the ids are: {}",
                err
            );
        }
    }
}

/// Only the exact software pairs are refused: hardware vendors, Mesa's 0x10005 (Honeykrisp and lavapipe alike), Google
/// and Microsoft devices other than the software ones, and a backend that reports no ids (0/0) are left to the type
/// and name layers.
#[test]
fn hardware_ids_are_accepted() {
    for (vendor, device) in [
        (0x10DE, 0x2684),
        (0x1002, 0x744C),
        (0x8086, 0x56A0),
        (0x106B, 0x0),
        (0x10005, 0x0),
        (0x10005, 0x1234),
        (0x1AE0, 0x1),
        (0x1414, 0x8D),
        (0, 0),
    ] {
        assert!(
            check_adapter(&info_ids(DeviceKind::Discrete, vendor, device)).is_ok(),
            "{:#x}/{:#x}",
            vendor,
            device
        );
    }
}

/// Honeykrisp, the Asahi Linux Vulkan driver for Apple Silicon GPUs, reports Vulkan's Mesa vendor id 0x10005 with
/// device 0 and type integrated: the same ids as lavapipe. It is real hardware, so ids alone must not refuse it.
#[test]
fn honeykrisp_with_lavapipes_ids_is_admitted() {
    let honeykrisp = AdapterInfo {
        name: "Apple M1 Max (G13C C0)".to_string(),
        backend: "vulkan".to_string(),
        driver: "Honeykrisp Mesa 25.1.0".to_string(),
        kind: DeviceKind::Integrated,
        vendor: 0x10005,
        device: 0,
    };
    assert_eq!(check_adapter(&honeykrisp), Ok(()));
}

/// The pair to Honeykrisp: lavapipe as wgpu reports it (the same 0x10005 / 0 ids) is refused by its cpu type, and
/// with its type hidden, by its llvmpipe name.
#[test]
fn lavapipe_with_the_same_ids_is_refused_by_type_and_name() {
    let lavapipe = AdapterInfo {
        name: "llvmpipe (LLVM 17.0.6, 256 bits)".to_string(),
        backend: "vulkan".to_string(),
        driver: "llvmpipe Mesa 24.0.9 (LLVM 17.0.6)".to_string(),
        kind: DeviceKind::Cpu,
        vendor: 0x10005,
        device: 0,
    };
    let err = check_adapter(&lavapipe).unwrap_err();
    assert!(err.contains("its device type is cpu"), "{}", err);
    let err = check_adapter(&AdapterInfo {
        kind: DeviceKind::Integrated,
        ..lavapipe
    })
    .unwrap_err();
    assert!(err.contains("software driver (llvmpipe)"), "{}", err);
}

#[test]
fn software_driver_string_is_refused() {
    assert!(check_adapter(&info("Some GPU", "Mesa llvmpipe", DeviceKind::Other)).is_err());
}

#[test]
fn hardware_is_accepted() {
    for (n, k) in [("Apple M3", DeviceKind::Integrated), ("NVIDIA RTX 4090", DeviceKind::Discrete), ("Virtio GPU", DeviceKind::Virtual)] {
        assert!(check_adapter(&info(n, "", k)).is_ok(), "{}", n);
    }
}

#[test]
fn discrete_beats_integrated_and_software_is_skipped() {
    let infos = vec![
        info("llvmpipe", "", DeviceKind::Cpu),
        info("Intel UHD", "", DeviceKind::Integrated),
        info("NVIDIA RTX", "", DeviceKind::Discrete),
    ];
    assert_eq!(pick_adapter(&infos), Ok(2));
}

#[test]
fn only_software_means_no_device_and_the_error_lists_each() {
    let infos = vec![info("llvmpipe", "", DeviceKind::Cpu), info("SwiftShader", "", DeviceKind::Cpu)];
    let err = pick_adapter(&infos).unwrap_err();
    assert!(err.contains("llvmpipe") && err.contains("SwiftShader"), "{}", err);
}

#[test]
fn no_adapters_is_an_error() {
    assert!(pick_adapter(&[]).unwrap_err().contains("no GPU adapter"));
}

#[test]
fn device_new_refuses_a_software_backend() {
    let software = wj_gpu::FakeBackend::new(info("llvmpipe", "", DeviceKind::Cpu));
    let err = Device::new(Box::new(software)).err().expect("software device is refused");
    assert!(err.contains("refusing software adapter"), "{}", err);
}
