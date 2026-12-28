//! `std::test::TestEnv` and `simulate`: a simulated environment per test (interpreter only).
//!
//! A `TestEnv` is a handle (copies share it). Its builders set what the environment starts with: files, a seed for the
//! random stream and the simulated host, the wall-clock time, and lines of standard input. `simulate(env, body)` runs
//! `body` with the environment's effect port, random stream, clock and captured output in place of the test's own
//! (`Interpreter::in_world`, `effect_port/scope.rs`), and puts the test's own back when `body` returns, fails or
//! panics. A task `body` starts stays in the environment; a task started outside never runs in it. The environment
//! keeps what was done in it: `stdout()`, `stderr()` and `files()` read it back, and a second `simulate` with the same
//! environment goes on from there. Time in an environment moves only by sleeps and `advance`.

use super::*;
use crate::interpreter::effect_port::scope::{Ambient, WorldRef, WorldSlot};
use crate::interpreter::effect_port::sim::{SimConfig, World};
use crate::interpreter::effect_port::{log::Header, EffectPort};
use crate::interpreter::native::{downcast, Native};
use crate::interpreter::value::Key;
use rand::SeedableRng;
use std::any::Any;
use std::cell::RefCell;
use std::collections::BTreeMap;

const TYPE: &str = "TestEnv";

struct State {
    seed: u64,
    /// Wall-clock nanoseconds the next `simulate` starts at.
    now: i128,
    /// Where relative paths resolve and what `env::temp_dir()` returns.
    cwd: String,
    tmp: String,
    /// Files and stdin lines given before the environment first ran (afterward they go straight into its host).
    files: Vec<(String, Vec<u8>)>,
    stdin: Vec<String>,
    /// The environment's state (the simulated host, the random stream, the output), made when it first runs: parked
    /// in the slot, or in the interpreter while a task in this environment runs.
    slot: Option<WorldRef>,
    /// A `simulate` with this environment has not returned yet.
    active: bool,
}

struct WorldObj(RefCell<State>);

impl Native for WorldObj {
    fn type_name(&self) -> &'static str {
        TYPE
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
}

fn world(v: &Value) -> R<&WorldObj> {
    downcast::<WorldObj>(v)
        .ok_or_else(|| semantic(format!("expected a TestEnv, found {}", v.type_name())))
}

fn header(seed: u64) -> Header {
    Header {
        program: String::new(),
        compiler: env!("CARGO_PKG_VERSION").to_string(),
        sched_seed: seed,
        sim_seed: Some(seed),
        hash_seed: seed,
        rng_seed: seed,
        deterministic_time: true,
        args: Vec::new(),
        grants: Vec::new(),
    }
}

fn put_file(w: &mut World, path: &str, data: Vec<u8>) -> R<()> {
    let fs = w.fs_mut();
    let abs = fs.abs(path);
    if let Some((dir, _)) = abs.rsplit_once('/') {
        fs.create_dir_all(if dir.is_empty() { "/" } else { dir })
            .map_err(|e| panic_ctl(format!("TestEnv::with_file({path}): {e}")))?;
    }
    fs.write(&abs, data)
        .map_err(|e| panic_ctl(format!("TestEnv::with_file({path}): {e}")))
}

/// The simulated host, built the first time the environment runs.
fn build_port(st: &mut State) -> R<EffectPort> {
    let cfg = SimConfig {
        seed: st.seed,
        faults: 0.0,
    };
    let mut w = World::new(
        &cfg,
        std::path::Path::new(&st.cwd),
        std::path::Path::new(&st.tmp),
    );
    let _ = w.fs_mut().create_dir_all(&st.tmp);
    for (p, data) in std::mem::take(&mut st.files) {
        put_file(&mut w, &p, data)?;
    }
    w.stdin.extend(std::mem::take(&mut st.stdin));
    Ok(EffectPort::simulate(w, header(st.seed)))
}

fn payload(it: &mut Interpreter, v: Value, what: &str) -> R<Vec<u8>> {
    match crate::interpreter::place::deref_value(v)? {
        Value::Str(s) => Ok(s.as_bytes().to_vec()),
        other => it
            .to_items(other)?
            .into_iter()
            .map(|x| match x {
                Value::Int(n, _) => Ok(n as u8),
                o => Err(semantic(format!(
                    "`{what}` expects a string or bytes, found a list of {}",
                    o.type_name()
                ))),
            })
            .collect(),
    }
}

/// `TestEnv::new()`: an empty file system rooted where the test runs, seed 0, the clock at the simulated epoch.
fn new_world(it: &mut Interpreter) -> Value {
    let cwd = std::fs::canonicalize(it.current_dir_io().unwrap_or_default()).unwrap_or_default();
    let tmp = it
        .caps
        .as_ref()
        .and_then(|g| g.scratch())
        .map_or_else(|| cwd.join("tmp"), std::path::Path::to_path_buf);
    Value::Native(Rc::new(WorldObj(RefCell::new(State {
        seed: 0,
        now: super::time::FIXED_EPOCH_NS,
        cwd: cwd.to_string_lossy().to_string(),
        tmp: tmp.to_string_lossy().to_string(),
        files: Vec::new(),
        stdin: Vec::new(),
        slot: None,
        active: false,
    }))))
}

/// The environment's state wherever it is now: in the interpreter while it is in place, else parked in its slot.
fn with_state<T>(
    it: &mut Interpreter,
    st: &State,
    f: impl FnOnce(&mut Interpreter, Option<&mut Ambient>) -> T,
) -> T {
    match &st.slot {
        Some(slot) if !it.is_in_place(slot) => f(it, slot.parked.borrow_mut().as_mut()),
        Some(_) => f(it, None),
        None => f(it, None),
    }
}

/// The environment's simulated host, wherever it is now (`None` before it first runs).
fn with_sim<T>(it: &mut Interpreter, st: &State, f: impl FnOnce(&mut World) -> T) -> Option<T> {
    let slot = st.slot.as_ref()?;
    if it.is_in_place(slot) {
        let port = it.port.as_ref()?;
        let mut port = port.borrow_mut();
        port.world().map(f)
    } else {
        let mut parked = slot.parked.borrow_mut();
        parked.as_mut()?.port.as_mut()?.world().map(f)
    }
}

/// `simulate(env, body)`: run `body` in `env` and return what it returns.
fn simulate(it: &mut Interpreter, a: Vec<Value>) -> R {
    let w = arg(&a, 0, "simulate")?;
    let body = arg(&a, 1, "simulate")?;
    let obj = world(&w)?;
    let slot = {
        let mut st = obj.0.borrow_mut();
        if st.active {
            return Err(panic_ctl("simulate: this environment is already running (a `simulate` inside another with the same environment)"));
        }
        // inside, a monotonic reading is the scheduler's virtual clock (plus `advance`): the wall clock starts at `now`
        let wall_base = Some(st.now - it.sched.clock as i128);
        let slot = match st.slot.clone() {
            Some(slot) => {
                if let Some(a) = slot.parked.borrow_mut().as_mut() {
                    a.wall_base = wall_base;
                    a.clock_shift = 0;
                }
                slot
            }
            None => {
                let port = build_port(&mut st)?;
                WorldSlot::new(Ambient {
                    port: Some(port),
                    rng: Some(rand::rngs::StdRng::seed_from_u64(st.seed)),
                    deterministic: true,
                    wall_base,
                    clock_shift: 0,
                    output: Vec::new(),
                    capture_output: true,
                    err_output: Some(Vec::new()),
                    virtual_cwd: it.virtual_cwd.clone(),
                })
            }
        };
        st.slot = Some(slot.clone());
        st.active = true;
        slot
    };
    let out = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        it.in_world(slot, |it| {
            let r = it.call_value(&body, Vec::new());
            (r, it.wall_ns())
        })
    }));
    let mut st = obj.0.borrow_mut();
    st.active = false;
    match out {
        Ok((r, now)) => {
            st.now = now;
            r
        }
        Err(p) => {
            drop(st);
            std::panic::resume_unwind(p)
        }
    }
}

fn files(it: &mut Interpreter, st: &mut State) -> Value {
    let cwd = format!("{}/", st.cwd.trim_end_matches('/'));
    let shown = |p: &str| p.strip_prefix(&cwd).unwrap_or(p).to_string();
    // keys are strings: nothing in them can change while the map holds them
    #[allow(clippy::mutable_key_type)]
    let mut m = BTreeMap::new();
    let mut add = |p: &str, b: &[u8]| {
        m.insert(
            Key(Value::str(shown(p))),
            Value::str(String::from_utf8_lossy(b).into_owned()),
        );
    };
    let live = with_sim(it, st, |w| {
        w.fs()
            .files()
            .map(|(p, b)| (p.to_string(), b.to_vec()))
            .collect::<Vec<_>>()
    });
    match live {
        Some(fs) => fs.iter().for_each(|(p, b)| add(p, b)),
        None => {
            let base = std::path::Path::new(&st.cwd);
            st.files
                .iter()
                .for_each(|(p, b)| add(&base.join(p).to_string_lossy(), b))
        }
    }
    Value::hash_map(m)
}

pub(super) fn register(r: &mut Registry) {
    r.type_name(TYPE);
    r.func("TestEnv::new", |it, _| Ok(new_world(it)));
    r.func("test::TestEnv::new", |it, _| Ok(new_world(it)));
    r.func("simulate", simulate);
    r.func("test::simulate", simulate);
    r.native(TYPE, "with_seed", |_, v, a| {
        let seed = arg_int(&a, 0, "TestEnv::with_seed")?;
        let mut st = world(v)?.0.borrow_mut();
        if st.slot.is_some() || st.active {
            return Err(panic_ctl("TestEnv::with_seed: the environment has already run; set its seed before the first `simulate`"));
        }
        st.seed = seed as u64;
        Ok(v.clone())
    });
    r.native(TYPE, "with_file", |it, v, a| {
        let path = arg_str(&a, 0, "TestEnv::with_file")?;
        let data = payload(it, arg(&a, 1, "TestEnv::with_file")?, "TestEnv::with_file")?;
        let mut st = world(v)?.0.borrow_mut();
        match with_sim(it, &st, |w| put_file(w, &path, data.clone())) {
            Some(r) => r?,
            None => st.files.push(((*path).clone(), data)),
        }
        Ok(v.clone())
    });
    r.native(TYPE, "with_stdin", |it, v, a| {
        let text = arg_str(&a, 0, "TestEnv::with_stdin")?;
        let lines: Vec<String> = text.split_inclusive('\n').map(str::to_string).collect();
        let mut st = world(v)?.0.borrow_mut();
        if with_sim(it, &st, |w| w.stdin.extend(lines.clone())).is_none() {
            st.stdin.extend(lines);
        }
        Ok(v.clone())
    });
    r.native(TYPE, "with_clock", |_, v, a| {
        let secs = arg_int(&a, 0, "TestEnv::with_clock")?;
        let mut st = world(v)?.0.borrow_mut();
        if st.active {
            return Err(panic_ctl(
                "TestEnv::with_clock: the environment is running; use `advance` to move its clock",
            ));
        }
        st.now = secs
            .checked_mul(1_000_000_000)
            .ok_or_else(|| panic_ctl("TestEnv::with_clock: time out of range"))?;
        Ok(v.clone())
    });
    r.native(TYPE, "advance", |it, v, a| {
        let ns = super::time::duration_ns(&arg(&a, 0, "TestEnv::advance")?)?;
        if ns < 0 {
            return Err(panic_ctl("TestEnv::advance: the clock never goes back"));
        }
        let mut st = world(v)?.0.borrow_mut();
        if !st.active {
            st.now += ns;
        }
        with_state(it, &st, |it, parked| match parked {
            Some(a) => a.clock_shift += ns,
            None if st.slot.is_some() => it.clock_shift += ns,
            None => {}
        });
        Ok(Value::Unit)
    });
    r.native(TYPE, "stdout", |it, v, _| {
        let st = world(v)?.0.borrow();
        Ok(Value::str(with_state(it, &st, |it, parked| match parked {
            Some(a) => a.output.concat(),
            None if st.slot.is_some() => it.get_output(),
            None => String::new(),
        })))
    });
    r.native(TYPE, "stderr", |it, v, _| {
        let st = world(v)?.0.borrow();
        Ok(Value::str(with_state(it, &st, |it, parked| match parked {
            Some(a) => a
                .err_output
                .as_ref()
                .map(|e| e.concat())
                .unwrap_or_default(),
            None if st.slot.is_some() => it.get_err_output(),
            None => String::new(),
        })))
    });
    r.native(TYPE, "files", |it, v, _| {
        let mut st = world(v)?.0.borrow_mut();
        Ok(files(it, &mut st))
    });
}
