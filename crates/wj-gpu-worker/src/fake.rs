//! A CPU-backed device with the kernel IR's reference semantics (`kir::eval_lane`), so every route, cap and fallback
//! is testable without a GPU (inside the Mac sandbox too). Its faults are set by the harness that builds it, never by a
//! job.

use crate::kir::{self, Data, EvalMode, Kernel, Width};
use crate::worker::{Admitted, Device, DeviceError, Output};
use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// A fault the fake device injects.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    None,
    /// Flip the low mantissa bit of lane `l`'s stored values (a wrong answer the client must catch).
    CorruptLane(u32),
    /// Every launch fails with device-lost.
    LoseDevice,
    /// Sleep this long before computing (deadline tests).
    Delay(u64),
    /// Flag every `k`-th lane (a device that cannot do those lanes bit-exactly).
    FlagEvery(u32),
    /// At the first launch only: flag every `k`-th lane and store a wrong value there, in the result and in a resident
    /// buffer alike.
    FlagWrong(u32),
    /// Flush subnormal results to zero (a device without the precise contract).
    Ftz,
    /// Answer correctly for this many launches, then flip every stored lane (a device that goes wrong after the
    /// client stopped comparing in full).
    CorruptAfter(u64),
    /// Answer correctly for this many launches, lose the device at the next one, then work again with nothing held.
    LoseAfter(u64),
    /// Forget every resident buffer once, right after this many launches (at least 1), as a restarted worker would.
    Restart(u64),
    /// Every read-back of a resident buffer fails (no staging memory); the buffers stay.
    ReadFails,
    /// The exact lowering over a native division up to 2 ULP off (WGSL allows 2.5): the residual step must give
    /// CPU-identical lanes.
    Div25Ulp,
    /// The exact lowering over a native square root 1 ULP off.
    Sqrt1Ulp,
    /// The exact lowering over a native division and square root off by anything the specs allow (`kir::Bound::spec`
    /// with this seed): the residual steps must give CPU-identical lanes.
    Bounded(u32),
    /// The exact lowering on a device that fuses `a * b + c` wherever the shader lets it.
    Contract,
    /// The exact lowering on a device that flushes f64 subnormals to zero: the guards must flag every lane it touches.
    FtzF64,
}

impl Fault {
    /// The evaluation mode this fault runs the kernel under.
    pub fn mode(self) -> EvalMode {
        let lowered = |native| EvalMode {
            ftz: false,
            guards: kir::Guards::Lowered,
            native,
        };
        match self {
            Fault::Ftz => EvalMode {
                ftz: true,
                ..EvalMode::default()
            },
            Fault::Div25Ulp => lowered(kir::Native::Div25Ulp),
            Fault::Sqrt1Ulp => lowered(kir::Native::Sqrt1Ulp),
            Fault::Bounded(seed) => lowered(kir::Native::Bounded(kir::Bound::spec(seed))),
            Fault::Contract => lowered(kir::Native::Contract),
            Fault::FtzF64 => lowered(kir::Native::FtzF64),
            _ => EvalMode::default(),
        }
    }
}

/// The fake device.
#[derive(Clone, Debug)]
pub struct FakeDevice {
    pub admitted: Admitted,
    pub fault: Fault,
    /// Launches run so far.
    pub launches: u64,
    /// Elements held in resident slots right now (shared, so a test sees it while the worker owns the device).
    pub held_elems: Arc<AtomicU64>,
    /// The budget it reports, and the largest buffer it keeps.
    pub budget: Option<u64>,
    pub max_buffer: u64,
    slots: HashMap<u64, Data>,
    epoch: u64,
}

impl FakeDevice {
    pub fn new(admitted: Admitted, fault: Fault) -> FakeDevice {
        FakeDevice {
            admitted,
            fault,
            launches: 0,
            held_elems: Arc::default(),
            budget: Some(1 << 30),
            max_buffer: u64::MAX,
            slots: HashMap::new(),
            epoch: 0,
        }
    }

    fn count(&self) {
        self.held_elems.store(self.slots.values().map(|d| d.len() as u64).sum(), Ordering::SeqCst);
    }
}

impl Device for FakeDevice {
    fn key(&self) -> String {
        format!("fake-cpu-{:?}", self.fault).to_lowercase()
    }

    fn admitted(&self) -> Admitted {
        self.admitted
    }

    fn store(&mut self, slot: u64, _width: Width, data: Data) -> Result<(), DeviceError> {
        if self.fault == Fault::LoseDevice {
            return Err(DeviceError::Lost);
        }
        self.slots.insert(slot, data);
        self.count();
        Ok(())
    }

    fn free(&mut self, slot: u64) {
        self.slots.remove(&slot);
        self.count();
    }

    fn load(&mut self, slot: u64, lo: u64, n: u64) -> Result<Data, DeviceError> {
        if self.fault == Fault::ReadFails {
            return Err(DeviceError::OutOfMemory);
        }
        let (lo, hi) = (lo as usize, (lo + n) as usize);
        match self.slots.get(&slot) {
            Some(Data::Float(v)) => v.get(lo..hi).map(|v| Data::Float(v.to_vec())),
            Some(Data::Int(v)) => v.get(lo..hi).map(|v| Data::Int(v.to_vec())),
            _ => None,
        }
        .ok_or(DeviceError::Lost)
    }

    fn reset(&mut self) {
        self.slots.clear();
        self.count();
        self.epoch += 1;
    }

    fn epoch(&self) -> u64 {
        self.epoch
    }

    fn budget(&self) -> Option<u64> {
        self.budget
    }

    fn max_buffer_size(&self) -> u64 {
        self.max_buffer
    }

    fn run(&mut self, k: &Kernel, deadline: Instant) -> Result<Output, DeviceError> {
        self.launches += 1;
        match self.fault {
            Fault::LoseDevice => return Err(DeviceError::Lost),
            Fault::LoseAfter(c) if self.launches == c + 1 => return Err(DeviceError::Lost),
            Fault::Delay(ms) => std::thread::sleep(Duration::from_millis(ms)),
            _ => {}
        }
        // bind the resident slots
        let resident: Vec<(usize, u64)> = k.bufs.iter().enumerate().filter_map(|(i, b)| match b.data {
            Data::Resident { name, .. } => Some((i, name)),
            _ => None,
        }).collect();
        let mut bound = Cow::Borrowed(k);
        for &(i, slot) in &resident {
            bound.to_mut().bufs[i].data = self.slots.get(&slot).ok_or(DeviceError::Lost)?.clone();
        }
        let k = &*bound;
        let mode = self.fault.mode();
        let mut out = kir::outputs(k);
        let mut scratch = kir::scratch();
        let mut flags = Vec::new();
        for lane in 0..k.n {
            if lane % 4096 == 0 && Instant::now() > deadline {
                return Err(DeviceError::Timeout);
            }
            if kir::eval_lane(k, lane, &mut out, mode, &mut scratch) {
                flags.push(lane);
            }
            let every = match self.fault {
                Fault::FlagEvery(e) => e,
                Fault::FlagWrong(e) if self.launches == 1 => e,
                _ => 0,
            };
            if every > 0 && lane % every == 0 {
                flags.push(lane);
            }
        }
        if Instant::now() > deadline {
            return Err(DeviceError::Timeout);
        }
        let lo = k.lo as usize;
        let outs: Vec<Vec<f64>> = k
            .bufs
            .iter()
            .zip(out)
            .filter(|(b, _)| b.written)
            .map(|(_, mut v)| {
                if let Fault::CorruptLane(l) = self.fault {
                    if let Some(x) = v.get_mut(lo + l as usize).filter(|_| l < k.n) {
                        *x = flip(*x, k.width);
                    }
                }
                if matches!(self.fault, Fault::CorruptAfter(c) if self.launches > c) {
                    for x in &mut v[lo..lo + k.n as usize] {
                        *x = flip(*x, k.width);
                    }
                }
                if matches!(self.fault, Fault::FlagWrong(_)) {
                    for &l in &flags {
                        v[lo + l as usize] = flip(v[lo + l as usize], k.width);
                    }
                }
                v[lo..lo + k.n as usize].to_vec()
            })
            .collect();
        // a written resident buffer keeps what the kernel stored
        for ((i, _), lanes) in k.bufs.iter().enumerate().filter(|(_, b)| b.written).zip(&outs) {
            if let Some(&(_, slot)) = resident.iter().find(|(r, _)| *r == i) {
                if let Some(Data::Float(v)) = self.slots.get_mut(&slot) {
                    v[lo..lo + lanes.len()].copy_from_slice(lanes);
                }
            }
        }
        if self.fault == Fault::Restart(self.launches) {
            self.reset();
        }
        Ok(Output { outs, flags })
    }
}

fn flip(x: f64, w: kir::Width) -> f64 {
    match w {
        kir::Width::F32 => f32::from_bits((x as f32).to_bits() ^ 1) as f64,
        kir::Width::F64 => f64::from_bits(x.to_bits() ^ 1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kir::{Buf, Data, FOp, Guards, Op, Width};
    use crate::lower::model::tests::Rng;
    use crate::worker::Admitted;

    /// Operand values that exercise the guards and the rounding: random bit patterns, normal-range values, and the
    /// edges (zeros, subnormals, infinities, NaN, window edges).
    fn operands(w: Width, n: usize, seed: u64) -> (Vec<f64>, Vec<f64>) {
        let mut r = Rng(seed);
        let at = |x: u64| match w {
            Width::F32 => f32::from_bits(x as u32) as f64,
            Width::F64 => f64::from_bits(x),
        };
        let (a, b): (Vec<f64>, Vec<f64>) = (0..n)
            .map(|i| match i % 3 {
                0 => (at(r.next()), at(r.next())),
                1 => {
                    let (x, y) = (r.next(), r.next());
                    let norm = |v: u64, span: u64| match w {
                        Width::F32 => f32::from_bits(
                            (v as u32 & 0x807F_FFFF)
                                | (((127 - span as i64 / 2 + (v >> 40) as i64 % span as i64)
                                    as u32)
                                    << 23),
                        ) as f64,
                        Width::F64 => f64::from_bits(
                            (v & 0x800F_FFFF_FFFF_FFFF)
                                | (((1023 - span as i64 / 2 + (v >> 52) as i64 % span as i64)
                                    as u64)
                                    << 52),
                        ),
                    };
                    (norm(x, 60), norm(y, 60))
                }
                _ => {
                    let edge = |v: u64| match w {
                        Width::F32 => [
                            0.0,
                            -0.0,
                            1.0,
                            f32::MIN_POSITIVE as f64,
                            f32::from_bits(1) as f64,
                            f32::INFINITY as f64,
                            f32::NAN as f64,
                            f32::MAX as f64,
                        ][(v % 8) as usize],
                        Width::F64 => [
                            0.0,
                            -0.0,
                            1.0,
                            f64::MIN_POSITIVE,
                            5e-324,
                            f64::INFINITY,
                            f64::NAN,
                            f64::MAX,
                        ][(v % 8) as usize],
                    };
                    (edge(r.next()), at(r.next()))
                }
            })
            .unzip();
        (a, b)
    }

    /// `out = (x op y) op2 z` with one store, over 2^16 lanes: exercises chains (a product into a sum).
    fn kernel(w: Width, f: FOp, g: Option<FOp>, seed: u64) -> Kernel {
        let n = 1 << 16;
        let (a, b) = operands(w, n, seed);
        let (c, _) = operands(w, n, seed ^ 0x5555);
        let mut ops = vec![Op::Load(0, 0), Op::Load(1, 0), Op::Load(2, 0)];
        ops.push(Op::F(f, 0, f.binary().then_some(1)));
        let last = match g {
            Some(g) => {
                ops.push(Op::F(g, 3, g.binary().then_some(2)));
                4
            }
            None => 3,
        };
        ops.push(Op::Store(3, last));
        Kernel {
            width: w,
            lo: 0,
            n: n as u32,
            bufs: vec![
                Buf {
                    data: Data::Float(a),
                    written: false,
                },
                Buf {
                    data: Data::Float(b),
                    written: false,
                },
                Buf {
                    data: Data::Float(c),
                    written: false,
                },
                Buf {
                    data: Data::Float(vec![7.0; n]),
                    written: true,
                },
            ],
            unis: vec![],
            ops,
        }
    }

    /// Run the kernel under `fault` and compare every lane and the flag set with the specification oracle.
    fn same_as_oracle(k: &Kernel, fault: Fault) {
        let deadline = Instant::now() + Duration::from_secs(600);
        let got = FakeDevice::new(
            Admitted {
                f32: true,
                f64: true,
            },
            fault,
        )
        .run(k, deadline)
        .expect("fake run");
        let mut out = kir::outputs(k);
        let mut s = kir::scratch();
        let spec = EvalMode {
            guards: Guards::Spec,
            ..EvalMode::default()
        };
        let want: Vec<u32> = (0..k.n)
            .filter(|l| kir::eval_lane(k, *l, &mut out, spec, &mut s))
            .collect();
        assert_eq!(
            got.flags, want,
            "{fault:?} {:?}: flagged lanes differ from the specification",
            k.ops
        );
        assert!(
            want.len() < k.n as usize * 9 / 10,
            "{fault:?} {:?}: at least a tenth of the lanes must be answered on the device",
            k.ops
        );
        let o = &out[3];
        for (l, (x, y)) in got.outs[0].iter().zip(o).enumerate() {
            assert_eq!(
                kir::bits_at(k.width, *x),
                kir::bits_at(k.width, *y),
                "{fault:?} {:?} lane {l}: {x:e} vs {y:e}",
                k.ops
            );
        }
    }

    #[test]
    fn exact_lowering_is_cpu_identical_under_every_native_fault() {
        let chains: [(FOp, Option<FOp>); 8] = [
            (FOp::Div, None),
            (FOp::Sqrt, None),
            (FOp::Mul, Some(FOp::Add)),
            (FOp::Mul, Some(FOp::Sub)),
            (FOp::Add, Some(FOp::Mul)),
            (FOp::Div, Some(FOp::Sqrt)),
            (FOp::Min, Some(FOp::Round)),
            (FOp::Max, Some(FOp::Floor)),
        ];
        for w in [Width::F32, Width::F64] {
            for (i, (f, g)) in chains.iter().enumerate() {
                let k = kernel(w, *f, *g, 0xC0FF_EE00 + i as u64);
                for fault in [
                    Fault::Div25Ulp,
                    Fault::Sqrt1Ulp,
                    Fault::Bounded(1),
                    Fault::Bounded(2),
                    Fault::Bounded(0x5EED_B0B0),
                    Fault::Contract,
                    Fault::FtzF64,
                ] {
                    same_as_oracle(&k, fault);
                }
            }
        }
    }
}
