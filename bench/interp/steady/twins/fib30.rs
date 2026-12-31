// Naive recursion: fib(size) with a base case shifted by the seed, so every call depends on it.
use std::hint::black_box;
use std::time::Instant;

const P: i64 = 1_000_000_007;

fn fold(h: i64, v: i64) -> i64 {
    (h * 31 + v % P + P) % P
}

fn fib(n: i64, base: i64) -> i64 {
    if n < 2 {
        return n + base;
    }
    fib(n - 1, base) + fib(n - 2, base)
}

fn kernel(n: i64, seed: i64) -> i64 {
    fold(seed, fib(n, seed % 1000))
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
