//! `std::test::TestEnv` and `simulate`: a simulated world per test (interpreter only).
//!
//! A `TestEnv` is a handle (copies share it). Its builders set what the world starts with: files, a seed for the random
//! stream and the simulated host, the wall-clock time, and lines of standard input. `simulate(world, body)` runs `body`
//! with the world's effect port, random stream, clock and captured output in place of the test's own
//! (`Interpreter::with_ambient`, `effect_port/scope.rs`), and puts the test's own back when `body` returns, fails or
//! panics. The world keeps what `body` did: `stdout()`, `stderr()` and `files()` read it back, and a second
//! `simulate` with the same world goes on from there. Time in a world moves only by sleeps and `advance`.

use super::*;
use crate::interpreter::effect_port::scope::Ambient;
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
    /// Files and stdin lines given before the world first ran (afterward they go straight into `port`).
    files: Vec<(String, Vec<u8>)>,
    stdin: Vec<String>,
    /// The simulated host, built when the world first runs.
    port: Option<EffectPort>,
    rng: Option<rand::rngs::StdRng>,
    stdout: Vec<String>,
    stderr: Vec<String>,
    /// `simulate` is running this world now: its port, clock and output are the interpreter's.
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

/// The simulated host, built the first time the world runs.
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
        port: None,
        rng: None,
        stdout: Vec::new(),
        stderr: Vec::new(),
        active: false,
    }))))
}

/// The world's simulated host, wherever it is now: in the interpreter while the world runs, else in the world.
fn with_sim<T>(it: &mut Interpreter, st: &mut State, f: impl FnOnce(&mut World) -> T) -> Option<T> {
    if st.active {
        let port = it.port.as_ref()?;
        let mut port = port.borrow_mut();
        port.world().map(f)
    } else {
        st.port.as_mut().and_then(|p| p.world()).map(f)
    }
}

/// `simulate(world, body)`: run `body` in `world` and return what it returns.
fn simulate(it: &mut Interpreter, a: Vec<Value>) -> R {
    let w = arg(&a, 0, "simulate")?;
    let body = arg(&a, 1, "simulate")?;
    let obj = world(&w)?;
    let ambient = {
        let mut st = obj.0.borrow_mut();
        if st.active {
            return Err(panic_ctl("simulate: this world is already running (an `simulate` inside another with the same world)"));
        }
        let port = match st.port.take() {
            Some(p) => p,
            None => build_port(&mut st)?,
        };
        let seed = st.seed;
        let rng = st
            .rng
            .take()
            .unwrap_or_else(|| rand::rngs::StdRng::seed_from_u64(seed));
        st.active = true;
        Ambient {
            port: Some(port),
            rng: Some(rng),
            deterministic: true,
            // inside, a monotonic reading is the scheduler's virtual clock (plus `advance`): the wall clock starts at `now`
            wall_base: Some(st.now - it.sched.clock as i128),
            clock_shift: 0,
            output: std::mem::take(&mut st.stdout),
            capture_output: true,
            err_output: Some(std::mem::take(&mut st.stderr)),
            virtual_cwd: it.virtual_cwd.clone(),
        }
    };
    let ((r, now), back) = it.with_ambient(ambient, |it| {
        let r = it.call_value(&body, Vec::new());
        (r, it.wall_ns())
    });
    let mut st = obj.0.borrow_mut();
    st.active = false;
    st.now = now;
    st.port = back.port;
    st.rng = back.rng;
    st.stdout = back.output;
    st.stderr = back.err_output.unwrap_or_default();
    r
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
        if st.port.is_some() || st.active {
            return Err(panic_ctl("TestEnv::with_seed: the world has already run; set its seed before the first `simulate`"));
        }
        st.seed = seed as u64;
        Ok(v.clone())
    });
    r.native(TYPE, "with_file", |it, v, a| {
        let path = arg_str(&a, 0, "TestEnv::with_file")?;
        let data = payload(it, arg(&a, 1, "TestEnv::with_file")?, "TestEnv::with_file")?;
        let mut st = world(v)?.0.borrow_mut();
        match with_sim(it, &mut st, |w| put_file(w, &path, data.clone())) {
            Some(r) => r?,
            None => st.files.push(((*path).clone(), data)),
        }
        Ok(v.clone())
    });
    r.native(TYPE, "with_stdin", |it, v, a| {
        let text = arg_str(&a, 0, "TestEnv::with_stdin")?;
        let lines: Vec<String> = text.split_inclusive('\n').map(str::to_string).collect();
        let mut st = world(v)?.0.borrow_mut();
        if with_sim(it, &mut st, |w| w.stdin.extend(lines.clone())).is_none() {
            st.stdin.extend(lines);
        }
        Ok(v.clone())
    });
    r.native(TYPE, "with_clock", |_, v, a| {
        let secs = arg_int(&a, 0, "TestEnv::with_clock")?;
        let mut st = world(v)?.0.borrow_mut();
        if st.active {
            return Err(panic_ctl(
                "TestEnv::with_clock: the world is running; use `advance` to move its clock",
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
        if st.active {
            it.clock_shift += ns;
        } else {
            st.now += ns;
        }
        Ok(Value::Unit)
    });
    r.native(TYPE, "stdout", |it, v, _| {
        let st = world(v)?.0.borrow();
        Ok(Value::str(if st.active {
            it.get_output()
        } else {
            st.stdout.concat()
        }))
    });
    r.native(TYPE, "stderr", |it, v, _| {
        let st = world(v)?.0.borrow();
        Ok(Value::str(if st.active {
            it.get_err_output()
        } else {
            st.stderr.concat()
        }))
    });
    r.native(TYPE, "files", |it, v, _| {
        let mut st = world(v)?.0.borrow_mut();
        Ok(files(it, &mut st))
    });
}
