//! Resident handle lifetime: a released handle can never reach another resource's data.
mod common;
use common::*;

/// Two devices both issue slot 0, generation 0 first. A handle names its device, so b refuses a's handle even though
/// b has a live buffer at the same slot: without the device check the read would return b's data.
#[test]
fn a_handle_from_another_device_is_refused() {
    let (mut a, mut b) = (device(), device());
    let ha = a.create_buffer("storage", 16).unwrap();
    let hb = b.create_buffer("storage", 16).unwrap();
    b.write_buffer(hb, 0, &[9; 16]).unwrap();
    assert_eq!((ha.index, ha.generation), (hb.index, hb.generation));
    assert_ne!(ha.device, hb.device);
    for e in [
        b.read_buffer(ha, 0, 16).unwrap_err(),
        b.write_buffer(ha, 0, &[1]).unwrap_err(),
        b.release(ha).unwrap_err(),
    ] {
        assert!(e.contains("belongs to another device"), "{}", e);
    }
    let s = b.create_shader(COMPUTE_WGSL).unwrap();
    let p = b.create_compute_pipeline(s, "double_u32").unwrap();
    assert!(b
        .dispatch(&compute(p, &[(0, 0, ha)], (1, 1, 1)))
        .unwrap_err()
        .contains("belongs to another device"));
    assert_eq!(
        b.read_buffer(hb, 0, 16).unwrap(),
        vec![9; 16],
        "b's own buffer is untouched"
    );
    assert_eq!(b.live_resources(), 3);
    a.release(ha).unwrap();
}

/// A handle with fields made up (it is plain data) is refused, never read as some resource.
#[test]
fn a_forged_handle_is_refused() {
    let mut d = device();
    let real = d.create_buffer("storage", 16).unwrap();
    let forged = [
        wj_gpu::Handle { device: 0, ..real },
        wj_gpu::Handle {
            index: real.index + 1,
            ..real
        },
        wj_gpu::Handle {
            generation: real.generation + 1,
            ..real
        },
    ];
    for h in forged {
        assert!(d.read_buffer(h, 0, 16).is_err(), "{:?}", h);
    }
    assert!(d.read_buffer(real, 0, 16).is_ok());
}

#[test]
fn released_handle_is_an_error_everywhere() {
    let mut d = device();
    let b = d.create_buffer("storage", 16).unwrap();
    d.release(b).unwrap();
    assert!(d.write_buffer(b, 0, &[0]).unwrap_err().contains("stale"));
    assert!(d.read_buffer(b, 0, 1).unwrap_err().contains("stale"));
    assert!(d.release(b).unwrap_err().contains("already released"));
}

#[test]
fn a_reused_slot_does_not_resurrect_the_old_handle() {
    let mut d = device();
    let old = d.create_buffer("storage", 16).unwrap();
    d.write_buffer(old, 0, &[42; 16]).unwrap();
    d.release(old).unwrap();
    let new = d.create_buffer("storage", 16).unwrap();
    // The slot is reused, but the stale copy must not read the new resource.
    assert!(d.read_buffer(old, 0, 16).is_err());
    assert_eq!(d.read_buffer(new, 0, 16).unwrap(), vec![0u8; 16]);
}

#[test]
fn release_frees_the_backend_resource() {
    let mut d = device();
    assert_eq!(d.live_resources(), 0);
    let b = d.create_buffer("storage", 16).unwrap();
    let t = d.create_texture(2, 2, 1, "rgba8unorm", false).unwrap();
    let s = d.create_shader(COMPUTE_WGSL).unwrap();
    assert_eq!(d.live_resources(), 3);
    d.release(b).unwrap();
    d.release(t).unwrap();
    d.release(s).unwrap();
    assert_eq!(d.live_resources(), 0);
}

#[test]
fn a_pass_naming_a_released_buffer_is_an_error() {
    let mut d = device();
    let s = d.create_shader(COMPUTE_WGSL).unwrap();
    let p = d.create_compute_pipeline(s, "iota_u32").unwrap();
    let b = d.create_buffer("storage", 16).unwrap();
    d.release(b).unwrap();
    assert!(d
        .dispatch(&compute(p, &[(0, 0, b)], (1, 1, 1)))
        .unwrap_err()
        .contains("released"));
}

#[test]
fn handle_kind_is_checked() {
    let mut d = device();
    let t = d.create_texture(2, 2, 1, "rgba8unorm", false).unwrap();
    assert!(d.read_buffer(t, 0, 4).unwrap_err().contains("expected"));
}
