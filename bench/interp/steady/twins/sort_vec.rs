// Library sort: `size` pseudo-random integers from the seed, sorted by the standard library, every element folded in.
use std::hint::black_box;
use std::time::Instant;

const P: i64 = 1_000_000_007;

fn fold(h: i64, v: i64) -> i64 {
    (h * 31 + v % P + P) % P
}

fn kernel(size: i64, seed: i64) -> i64 {
    let mut v: Vec<i64> = Vec::new();
    let mut x = seed;
    for _ in 0..size {
        x = (x * 1_103_515 + 12_345) % 2_147_483_648;
        v.push(x % 1_000_003);
    }
    v.sort();
    let mut h = seed;
    for x in v {
        h = fold(h, x);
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
