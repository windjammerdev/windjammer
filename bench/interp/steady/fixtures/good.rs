// The control Rust twin of the planted rows: every iteration lasts 60 ms.
use std::hint::black_box;
use std::thread::sleep;
use std::time::{Duration, Instant};

const P: i64 = 1_000_000_007;
const PACE: Duration = Duration::from_millis(60);

fn kernel(size: i64, seed: i64) -> i64 {
    let mut h = seed;
    for i in 0..size {
        h = (h * 31 + i) % P;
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
        sleep(PACE.saturating_sub(t0.elapsed()));
        let ns = t0.elapsed().as_nanos();
        eprintln!("ITER_NS {k} {ns} {seed}");
    }
    println!("{seed}");
}
