// A counting loop with a branch: `rounds` passes over 5,000,000 integers, each pass offset by the checksum so far.
use std::hint::black_box;
use std::time::Instant;

const P: i64 = 1_000_000_007;

fn fold(h: i64, v: i64) -> i64 {
    (h * 31 + v % P + P) % P
}

fn pass(offset: i64) -> i64 {
    let mut total = 0;
    for i in 0..5_000_000 {
        let x = i * 3 + offset;
        if x % 7 == 0 {
            total += x;
        } else {
            total -= 1;
        }
    }
    total
}

fn kernel(rounds: i64, seed: i64) -> i64 {
    let mut h = seed;
    for _ in 0..rounds {
        h = fold(h, pass(h % 1000));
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
