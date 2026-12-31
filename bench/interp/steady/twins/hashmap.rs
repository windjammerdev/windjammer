// HashMap counting: `size` updates over 10,007 keys, then every count read back in key order and folded in. The seed
// shifts the keys.
use std::collections::HashMap;
use std::hint::black_box;
use std::time::Instant;

const P: i64 = 1_000_000_007;

fn fold(h: i64, v: i64) -> i64 {
    (h * 31 + v % P + P) % P
}

fn kernel(size: i64, seed: i64) -> i64 {
    let mut m: HashMap<i64, i64> = HashMap::new();
    for i in 0..size {
        let k = (i * 7919 + seed) % 10007;
        let c = match m.get(&k) {
            Some(v) => *v,
            None => 0,
        };
        m.insert(k, c + i % 5);
    }
    let mut h = seed;
    for j in 0..10007 {
        if let Some(v) = m.get(&j) {
            h = fold(h, *v);
        }
    }
    h
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let iters: i64 = args[1].parse().unwrap();
    let size: i64 = args[2].parse().unwrap();
    let mut seed: i64 = args[3].parse().unwrap();
    for k in 1..=iters {
        let t0 = Instant::now();
        seed = black_box(kernel(black_box(size), black_box(seed)));
        let ns = t0.elapsed().as_nanos();
        eprintln!("ITER_NS {k} {ns} {seed}");
    }
    println!("{seed}");
}
