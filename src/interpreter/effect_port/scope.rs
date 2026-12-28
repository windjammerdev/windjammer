//! Scoped swaps of the effect port and the rest of the ambient state a test world replaces (`std::test::in_world`).
//!
//! `with_port` runs one call with another port (or none) and puts the previous one back; `with_ambient` does the same for
//! everything a simulated world decides: the port, the random stream, deterministic time, the wall clock and its shift,
//! the captured output and the working directory. The previous state comes back on every exit of the call: a normal
//! return, a Windjammer error or panic (an `Err(Ctl)` value), and a Rust panic unwinding through the call, which is
//! resumed once the state is restored. The state the call leaves behind is handed back, so a world keeps what its call
//! wrote. Swaps nest: each one restores exactly what it replaced.

use super::super::engine::Interpreter;
use super::EffectPort;
use std::cell::RefCell;
use std::panic::{catch_unwind, resume_unwind, AssertUnwindSafe};

/// Everything `with_ambient` replaces for the length of one call.
pub(crate) struct Ambient {
    pub port: Option<EffectPort>,
    pub rng: Option<rand::rngs::StdRng>,
    pub deterministic: bool,
    pub wall_base: Option<i128>,
    pub clock_shift: i128,
    pub output: Vec<String>,
    pub capture_output: bool,
    pub err_output: Option<Vec<String>>,
    pub virtual_cwd: Option<std::path::PathBuf>,
}

fn swap_port(it: &mut Interpreter, port: &mut Option<EffectPort>) {
    let mine = it.port.take().map(RefCell::into_inner);
    it.port = std::mem::replace(port, mine).map(RefCell::new);
}

/// Everything but the port, which `with_port` swaps inside this one.
fn swap_ambient(it: &mut Interpreter, a: &mut Ambient) {
    use std::mem::swap;
    swap(&mut it.rng, &mut a.rng);
    swap(&mut it.sched.deterministic, &mut a.deterministic);
    swap(&mut it.wall_base, &mut a.wall_base);
    swap(&mut it.clock_shift, &mut a.clock_shift);
    swap(&mut it.output, &mut a.output);
    swap(&mut it.capture_output, &mut a.capture_output);
    swap(&mut it.err_output, &mut a.err_output);
    swap(&mut it.virtual_cwd, &mut a.virtual_cwd);
}

impl Interpreter {
    /// Swap `state` in, run `f`, swap it back out (also when `f` unwinds), and return `f`'s result.
    fn scoped<S, T>(
        &mut self,
        state: &mut S,
        swap: fn(&mut Interpreter, &mut S),
        f: impl FnOnce(&mut Interpreter) -> T,
    ) -> T {
        swap(self, state);
        let r = catch_unwind(AssertUnwindSafe(|| f(self)));
        swap(self, state);
        r.unwrap_or_else(|p| resume_unwind(p))
    }

    /// Run `f` with `port` as the effect port (`None`: effects are live) and restore the previous port afterward.
    /// Returns `f`'s result and the port as `f` left it.
    pub(crate) fn with_port<T>(
        &mut self,
        port: Option<EffectPort>,
        f: impl FnOnce(&mut Interpreter) -> T,
    ) -> (T, Option<EffectPort>) {
        let mut port = port;
        let t = self.scoped(&mut port, swap_port, f);
        (t, port)
    }

    /// Run `f` under `ambient` and restore the previous ambient state afterward. Returns `f`'s result and the ambient
    /// state as `f` left it (its port, its output, ...).
    pub(crate) fn with_ambient<T>(
        &mut self,
        ambient: Ambient,
        f: impl FnOnce(&mut Interpreter) -> T,
    ) -> (T, Ambient) {
        let mut ambient = ambient;
        let port = ambient.port.take();
        let (t, port) = self.scoped(&mut ambient, swap_ambient, |it| it.with_port(port, f));
        ambient.port = port;
        (t, ambient)
    }
}

#[cfg(test)]
mod tests {
    use super::super::sim::{SimConfig, World};
    use super::super::{log::Header, EffectPort, Kind};
    use super::*;
    use crate::interpreter::error::{Ctl, ErrorKind, RuntimeError};
    use crate::interpreter::value::Value;
    use rand::Rng;
    use std::path::Path;

    fn sim_port(seed: u64) -> EffectPort {
        let header = Header {
            program: String::new(),
            compiler: String::new(),
            sched_seed: seed,
            sim_seed: Some(seed),
            hash_seed: seed,
            rng_seed: seed,
            deterministic_time: true,
            args: Vec::new(),
            grants: Vec::new(),
        };
        EffectPort::simulate(
            World::new(
                &SimConfig { seed, faults: 0.0 },
                Path::new("/w"),
                Path::new("/w/tmp"),
            ),
            header,
        )
    }

    fn seed_of(it: &mut Interpreter) -> Option<u64> {
        it.port
            .as_ref()
            .and_then(|p| p.borrow_mut().world().map(|w| w.seed))
    }

    fn ambient(seed: u64) -> Ambient {
        use rand::SeedableRng;
        Ambient {
            port: Some(sim_port(seed)),
            rng: Some(rand::rngs::StdRng::seed_from_u64(seed)),
            deterministic: true,
            wall_base: Some(42),
            clock_shift: 7,
            output: Vec::new(),
            capture_output: true,
            err_output: Some(Vec::new()),
            virtual_cwd: Some("/w".into()),
        }
    }

    #[test]
    fn with_port_swaps_in_and_restores() {
        let mut it = Interpreter::new();
        assert!(it.port_kind().is_none());
        let (kind, back) = it.with_port(Some(sim_port(1)), |it| it.port_kind());
        assert_eq!(kind, Some(Kind::Simulate));
        assert!(it.port_kind().is_none(), "the port leaked out of the call");
        assert_eq!(
            back.and_then(|mut p| p.world().map(|w| w.seed)),
            Some(1),
            "the call's port is handed back"
        );
    }

    #[test]
    fn nested_port_swaps_restore_each_level() {
        let mut it = Interpreter::new();
        it.set_port(sim_port(1));
        let (seen, _) = it.with_port(Some(sim_port(2)), |it| {
            let outer = seed_of(it);
            let (inner, _) = it.with_port(Some(sim_port(3)), seed_of);
            let (none, _) = it.with_port(None, |it| it.port_kind());
            (outer, inner, none, seed_of(it))
        });
        assert_eq!(seen, (Some(2), Some(3), None, Some(2)));
        assert_eq!(seed_of(&mut it), Some(1));
    }

    #[test]
    fn port_is_restored_after_a_windjammer_error() {
        let mut it = Interpreter::new();
        it.set_port(sim_port(1));
        let (r, _) = it.with_port(Some(sim_port(2)), |_| -> Result<Value, Ctl> {
            Err(Ctl::Err(Box::new(RuntimeError::new(
                ErrorKind::Panic,
                "boom",
            ))))
        });
        assert!(r.is_err());
        assert_eq!(seed_of(&mut it), Some(1));
    }

    #[test]
    fn port_is_restored_after_a_rust_panic() {
        let mut it = Interpreter::new();
        it.set_port(sim_port(1));
        let caught = catch_unwind(AssertUnwindSafe(|| {
            it.with_port(Some(sim_port(2)), |_| panic!("host panic"));
        }));
        assert!(caught.is_err(), "the panic is resumed after the restore");
        assert_eq!(seed_of(&mut it), Some(1));
    }

    #[test]
    fn ambient_swap_restores_everything_and_hands_back_the_world_state() {
        let mut it = Interpreter::new_capturing();
        it.write_out("outer\n");
        let before = (
            it.sched.deterministic,
            it.wall_base,
            it.clock_shift,
            it.err_output.is_some(),
            it.virtual_cwd.clone(),
        );
        let (draw, back) = it.with_ambient(ambient(9), |it| {
            it.write_out("inner\n");
            it.write_err("oops\n");
            assert_eq!(it.wall_ns(), 42 + it.mono_ns());
            it.rng.as_mut().map(|r| r.gen::<u64>())
        });
        assert_eq!(it.get_output(), "outer\n");
        assert_eq!(back.output.concat(), "inner\n");
        assert_eq!(
            back.err_output.map(|v| v.concat()).as_deref(),
            Some("oops\n")
        );
        assert_eq!(
            (
                it.sched.deterministic,
                it.wall_base,
                it.clock_shift,
                it.err_output.is_some(),
                it.virtual_cwd.clone()
            ),
            before
        );
        assert!(it.port_kind().is_none() && it.rng.is_none());
        // the same seed draws the same number in the next world: nothing of this one leaked into it
        let (again, _) = it.with_ambient(ambient(9), |it| it.rng.as_mut().map(|r| r.gen::<u64>()));
        assert_eq!(draw, again);
    }

    #[test]
    fn ambient_is_restored_after_a_rust_panic() {
        let mut it = Interpreter::new_capturing();
        let caught = catch_unwind(AssertUnwindSafe(|| {
            it.with_ambient(ambient(3), |it| {
                it.write_out("lost\n");
                panic!("host panic")
            });
        }));
        assert!(caught.is_err());
        assert!(
            it.port_kind().is_none()
                && it.rng.is_none()
                && it.wall_base.is_none()
                && it.clock_shift == 0
        );
        assert_eq!(it.get_output(), "");
    }
}
