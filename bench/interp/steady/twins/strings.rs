// String building: `size` interpolated numbers pushed onto a buffer that restarts past 1,000 bytes; the length of every
// full buffer is folded in. The seed sets the first number.
use std::hint::black_box;
use std::time::Instant;

const P: i64 = 1_000_000_007;

fn fold(h: i64, v: i64) -> i64 {
    (h * 31 + v % P + P) % P
}

fn kernel(size: i64, seed: i64) -> i64 {
    let mut s = String::new();
    let mut h = seed;
    for i in 0..size {
        s.push_str(&format!("{},", (i + seed) % 1000));
        if s.len() > 1000 {
            h = fold(h, s.len() as i64);
            s = String::new();
        }
    }
    fold(h, s.len() as i64)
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
