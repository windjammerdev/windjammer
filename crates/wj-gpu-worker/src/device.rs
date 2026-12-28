//! What the worker asks of a compute device (design §4), apart from the spool transport: so a real device and its
//! contract probe build and test on every OS, native Windows included, while `serve` stays unix-only.

use crate::kir::{Data, Kernel, Width};
use std::time::Instant;

/// What a device reports after its contract probes (design §4): the widths it computes bit-exactly.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Admitted {
    pub f32: bool,
    pub f64: bool,
}

impl Admitted {
    pub fn admits(self, w: Width) -> bool {
        match w {
            Width::F32 => self.f32,
            Width::F64 => self.f64,
        }
    }
}

/// A device failure: a job error, never retried (T6).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceError {
    Lost,
    Timeout,
    OutOfMemory,
    /// The device cannot run this kernel (its shader does not compile there, say): a job error, not a device fault.
    Unsupported,
}

/// A device's answer for a launch: the written buffers' lanes `lo..lo+n` and the flagged lanes (offsets from `lo`).
#[derive(Clone, Debug, PartialEq)]
pub struct Output {
    pub outs: Vec<Vec<f64>>,
    pub flags: Vec<u32>,
}

/// A compute device. The worker hands it validated kernels only. Its resident buffers are named by slot numbers the
/// worker assigns: a device never sees a client or a client's names.
pub trait Device {
    /// A stable key for the adapter and driver (calibration and bars are per key).
    fn key(&self) -> String;
    /// The widths that passed the contract probe.
    fn admitted(&self) -> Admitted;
    /// Keep `data` (floats at `width`) as the buffer `slot`.
    fn store(&mut self, slot: u64, width: Width, data: Data) -> Result<(), DeviceError>;
    /// Free the buffer `slot` (a slot the device no longer holds is fine).
    fn free(&mut self, slot: u64);
    /// Elements `lo..lo + n` of the buffer `slot` (the worker has checked the range).
    fn load(&mut self, slot: u64, lo: u64, n: u64) -> Result<Data, DeviceError>;
    /// Run a validated kernel before `deadline`. In a `Data::Resident` buffer `name` is the slot to bind; a written one
    /// keeps the lanes the kernel stores.
    fn run(&mut self, k: &Kernel, deadline: Instant) -> Result<Output, DeviceError>;
    /// Destroy the device's state (after a loss or a timeout at the worker's cap): every slot is gone.
    fn reset(&mut self);
    /// A count that changes whenever the device dropped its slots; the worker then forgets every resident name.
    fn epoch(&self) -> u64;
    /// The device's memory budget in bytes. `None`: it reports none, and a client then keeps nothing resident.
    fn budget(&self) -> Option<u64> {
        None
    }
    /// The largest buffer the device can keep, in bytes.
    fn max_buffer_size(&self) -> u64 {
        u64::MAX
    }
}
