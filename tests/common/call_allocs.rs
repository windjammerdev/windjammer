//! Heap use per interpreted call, counted by the allocator (no timing): passing a vector of untyped literals to a
//! `Vec<float>` parameter must not rebuild it each time (tree walker).

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use windjammer::interpreter::Interpreter;

struct Counting;
static BYTES: AtomicU64 = AtomicU64::new(0);

fn count(size: usize) {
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

fn loaded() -> (tempfile::TempDir, Interpreter) {
    let dir = tempfile::tempdir().unwrap();
    let main = dir.path().join("main.wj");
    std::fs::write(&main, SRC).unwrap();
    let mut it = Interpreter::new_capturing();
    it.set_engine_resolved(false);
    it.set_jit(false);
    it.load_program_at(&main).expect("load");
    (dir, it)
}

/// The bytes the evaluation of `src` allocates.
fn cost(it: &mut Interpreter, src: &str) -> u64 {
    let bytes = BYTES.load(Relaxed);
    it.repl_eval(src).unwrap_or_else(|e| panic!("{src}: {e:?}"));
    BYTES.load(Relaxed) - bytes
}

/// One test: the counter is process-wide, so nothing may run beside a measurement.
#[test]
fn heap_use_per_call_is_bounded() {
    std::thread::Builder::new()
        .stack_size(256 << 20)
        .spawn(|| {
            // tree walker: fifty more calls cost the same whatever the length of the vector they pass
            let (_dir, mut it) = loaded();
            let mut per_call = |len: u32| {
                cost(&mut it, &format!("reads({len}, 10)")); // the first run also pays for what later runs reuse
                let few = cost(&mut it, &format!("reads({len}, 10)"));
                let many = cost(&mut it, &format!("reads({len}, 60)"));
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
