//! The ambient state a test environment replaces (`std::test::simulate`), and which environment's state is in place.
//!
//! An environment decides the effect port, the random stream, deterministic time, the wall clock and its shift, the
//! captured output and the working directory: an [`Ambient`]. One of them is in the interpreter at a time: the state
//! of the environment the running task is in, or the state outside every environment. The others are parked: an
//! environment's in its [`WorldSlot`], the outside one in the interpreter (`outside`).
//!
//! A task is in the environment it was started in (`Interpreter::world`, which the scheduler saves and restores with
//! the rest of a task's context), and `put_in_place` runs whenever a task resumes. So a task started inside
//! `simulate` stays in that environment after `simulate` returns, a task started outside never runs in it, and an
//! environment outside the running one keeps its own files, output and clock. `in_world` runs one call in an
//! environment and puts the caller's back on every exit: a normal return, a Windjammer error or panic, and a Rust
//! panic unwinding through the call, which is resumed once the state is restored.

use super::super::engine::Interpreter;
use super::EffectPort;
use std::cell::RefCell;
use std::panic::{catch_unwind, resume_unwind, AssertUnwindSafe};
use std::rc::Rc;

/// Everything an environment decides.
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

/// One environment: its state while it is not in place.
pub(crate) struct WorldSlot {
    pub parked: RefCell<Option<Ambient>>,
}

pub(crate) type WorldRef = Rc<WorldSlot>;

impl WorldSlot {
    pub(crate) fn new(ambient: Ambient) -> WorldRef {
        Rc::new(WorldSlot {
            parked: RefCell::new(Some(ambient)),
        })
    }
}

fn same(a: &Option<WorldRef>, b: &Option<WorldRef>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => Rc::ptr_eq(x, y),
        _ => false,
    }
}

/// Exchange the interpreter's ambient state with `a`.
fn swap_ambient(it: &mut Interpreter, a: &mut Ambient) {
    use std::mem::swap;
    let mine = it.port.take().map(RefCell::into_inner);
    it.port = std::mem::replace(&mut a.port, mine).map(RefCell::new);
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
    /// Whether `world`'s state is the one in the interpreter now.
    pub(crate) fn is_in_place(&self, world: &WorldRef) -> bool {
        self.live_world
            .as_ref()
            .is_some_and(|w| Rc::ptr_eq(w, world))
    }

    /// Put the state of the running task's environment in place (outside every environment when it has none) and park
    /// the state that was there.
    pub(crate) fn put_in_place(&mut self) {
        if same(&self.live_world, &self.world) {
            return;
        }
        let incoming = match &self.world {
            Some(w) => w.parked.borrow_mut().take(),
            None => self.outside.take(),
        };
        let Some(mut a) = incoming else {
            unreachable!("an environment that is not in place is parked")
        };
        swap_ambient(self, &mut a);
        match &self.live_world {
            Some(w) => *w.parked.borrow_mut() = Some(a),
            None => self.outside = Some(a),
        }
        self.live_world = self.world.clone();
    }

    /// Run `f` in `world`, then put the caller's environment back (also when `f` unwinds), and return `f`'s result.
    pub(crate) fn in_world<T>(
        &mut self,
        world: WorldRef,
        f: impl FnOnce(&mut Interpreter) -> T,
    ) -> T {
        let caller = self.world.replace(world);
        self.put_in_place();
        let r = catch_unwind(AssertUnwindSafe(|| f(self)));
        self.world = caller;
        self.put_in_place();
        r.unwrap_or_else(|p| resume_unwind(p))
    }
}

#[cfg(test)]
mod tests {
    use super::super::sim::{SimConfig, World};
    use super::super::{log::Header, EffectPort};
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

    fn world(seed: u64) -> WorldRef {
        WorldSlot::new(ambient(seed))
    }

    #[test]
    fn in_world_puts_the_world_in_place_and_restores_the_outside() {
        let mut it = Interpreter::new_capturing();
        it.write_out("outer\n");
        let before = (
            it.sched.deterministic,
            it.wall_base,
            it.clock_shift,
            it.err_output.is_some(),
            it.virtual_cwd.clone(),
        );
        let w = world(9);
        let (seed, draw) = it.in_world(w.clone(), |it| {
            it.write_out("inner\n");
            it.write_err("oops\n");
            assert_eq!(it.wall_ns(), 42 + it.mono_ns());
            (seed_of(it), it.rng.as_mut().map(|r| r.gen::<u64>()))
        });
        assert_eq!(seed, Some(9));
        assert_eq!(it.get_output(), "outer\n");
        let parked = w.parked.borrow();
        let parked = parked.as_ref().expect("the world is parked again");
        assert_eq!(parked.output.concat(), "inner\n");
        assert_eq!(
            parked.err_output.as_ref().map(|v| v.concat()).as_deref(),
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
        assert!(it.port_kind().is_none() && it.rng.is_none() && it.outside.is_none());
        // the same seed draws the same number in another world: nothing of this one leaked into it
        let again = it.in_world(world(9), |it| it.rng.as_mut().map(|r| r.gen::<u64>()));
        assert_eq!(draw, again);
    }

    #[test]
    fn nested_worlds_park_the_outer_one() {
        let mut it = Interpreter::new();
        let (a, b) = (world(1), world(2));
        let seen = it.in_world(a.clone(), |it| {
            let inner = it.in_world(b.clone(), |it| {
                let outer_parked = a
                    .parked
                    .borrow()
                    .as_ref()
                    .and_then(|x| x.port.as_ref())
                    .is_some();
                (
                    seed_of(it),
                    outer_parked,
                    it.is_in_place(&b),
                    it.is_in_place(&a),
                )
            });
            (inner, seed_of(it))
        });
        assert_eq!(seen, ((Some(2), true, true, false), Some(1)));
        assert!(it.port_kind().is_none());
        assert!(a.parked.borrow().is_some() && b.parked.borrow().is_some());
    }

    #[test]
    fn switching_the_running_task_switches_the_world() {
        let mut it = Interpreter::new();
        let w = world(5);
        it.world = Some(w.clone());
        it.put_in_place();
        assert_eq!(seed_of(&mut it), Some(5));
        // another task, outside every world, resumes
        it.world = None;
        it.put_in_place();
        assert!(it.port_kind().is_none());
        assert!(w.parked.borrow().is_some());
        it.world = Some(w.clone());
        it.put_in_place();
        assert_eq!(seed_of(&mut it), Some(5));
    }

    #[test]
    fn the_outside_is_restored_after_a_windjammer_error() {
        let mut it = Interpreter::new();
        it.set_port(sim_port(1));
        let r = it.in_world(world(2), |_| -> Result<Value, Ctl> {
            Err(Ctl::Err(Box::new(RuntimeError::new(
                ErrorKind::Panic,
                "boom",
            ))))
        });
        assert!(r.is_err());
        assert_eq!(seed_of(&mut it), Some(1));
    }

    #[test]
    fn the_outside_is_restored_after_a_rust_panic() {
        let mut it = Interpreter::new_capturing();
        let caught = catch_unwind(AssertUnwindSafe(|| {
            it.in_world(world(3), |it| {
                it.write_out("lost\n");
                panic!("host panic")
            });
        }));
        assert!(caught.is_err(), "the panic is resumed after the restore");
        assert!(
            it.port_kind().is_none()
                && it.rng.is_none()
                && it.wall_base.is_none()
                && it.clock_shift == 0
        );
        assert!(it.world.is_none() && it.live_world.is_none());
        assert_eq!(it.get_output(), "");
    }
}
