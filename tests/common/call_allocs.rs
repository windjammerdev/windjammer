//! Heap use per interpreted call, counted by the allocator (no timing). Two costs this pins:
//! the machine-code unit of a function entered once per call must not regrow its cell list each time, and passing a
//! vector of untyped literals to a `Vec<float>` parameter must not rebuild it each time (tree walker).

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use windjammer::interpreter::Interpreter;

struct Counting;
static BLOCKS: AtomicU64 = AtomicU64::new(0);
static BYTES: AtomicU64 = AtomicU64::new(0);

fn count(size: usize) {
    BLOCKS.fetch_add(1, Relaxed);
    BYTES.fetch_add(size as u64, Relaxed);
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        count(l.size());
        System.alloc(l)
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        System.dealloc(p, l)
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        count(n);
        System.realloc(p, l, n)
    }
}

#[global_allocator]
static ALLOC: Counting = Counting;

const SRC: &str = r#"
struct Body {
    x: f64,
    v: f64,
}

fn advance(bodies: Vec<Body>, dt: f64) {
    let n = bodies.len()
    let mut i = 0
    while i < n {
        bodies[i].x += dt * bodies[i].v
        i += 1
    }
}

fn steps(n: int) {
    let mut bodies: Vec<Body> = Vec::new()
    bodies.push(Body { x: 0.0, v: 1.0 })
    bodies.push(Body { x: 1.0, v: 2.0 })
    let mut k = 0
    while k < n {
        advance(bodies, 0.5)
        k += 1
    }
}

fn get(v: Vec<float>, i: int) -> float {
    v[i as usize]
}

fn reads(len: int, calls: int) -> float {
    let mut v: Vec<float> = Vec::new()
    let mut k = 0
    while k < len {
        v.push(1.5)
        k += 1
    }
    let mut s = 0.0
    let mut c = 0
    while c < calls {
        s += get(v, c % len)
        c += 1
    }
    s
}

fn main() {}
"#;

fn loaded(resolved: bool) -> (tempfile::TempDir, Interpreter) {
    let dir = tempfile::tempdir().unwrap();
    let main = dir.path().join("main.wj");
    std::fs::write(&main, SRC).unwrap();
    let mut it = Interpreter::new_capturing();
    it.set_engine_resolved(resolved);
    it.set_jit(resolved);
    it.load_program_at(&main).expect("load");
    (dir, it)
}

/// `(blocks, bytes)` the evaluation of `src` allocates.
fn cost(it: &mut Interpreter, src: &str) -> (u64, u64) {
    let (blocks, bytes) = (BLOCKS.load(Relaxed), BYTES.load(Relaxed));
    it.repl_eval(src).unwrap_or_else(|e| panic!("{src}: {e:?}"));
    (BLOCKS.load(Relaxed) - blocks, BYTES.load(Relaxed) - bytes)
}

/// One test: the counters are process-wide, so nothing may run beside a measurement.
#[test]
fn heap_use_per_call_is_bounded() {
    std::thread::Builder::new()
        .stack_size(256 << 20)
        .spawn(|| {
            // resolved engine, hot unit: the argument reference and the boxed parameter (3 blocks), nothing else
            let (_dir, mut it) = loaded(true);
            cost(&mut it, "steps(3000)");
            let few = cost(&mut it, "steps(2000)").0;
            let many = cost(&mut it, "steps(12000)").0;
            let per_call = many.checked_sub(few).expect("more calls allocate no less") as f64 / 10_000.0;
            println!("blocks per call of a hot function unit: {per_call}");
            assert!(per_call < 3.5, "{per_call} blocks per call of a hot function unit");

            // tree walker: fifty more calls cost the same whatever the length of the vector they pass
            let (_dir, mut it) = loaded(false);
            let mut per_call = |len: u32| {
                cost(&mut it, &format!("reads({len}, 10)")); // the first run also pays for what later runs reuse
                let few = cost(&mut it, &format!("reads({len}, 10)")).1;
                let many = cost(&mut it, &format!("reads({len}, 60)")).1;
                many.checked_sub(few).expect("sixty calls allocate no less than ten") / 50
            };
            let (short, long) = (per_call(100), per_call(10_000));
            println!("bytes per walker call: {short} at 100, {long} at 10000");
            assert!(long < short * 2 + 1024, "bytes per call follow the vector's length: {short} at 100, {long} at 10000");
        })
        .unwrap()
        .join()
        .unwrap();
}
