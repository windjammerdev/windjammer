// Iterator chains with closures: `rounds` passes of map / filter / map / sum over 10,000 integers, each pass scaled by the
// checksum so far.
use std::hint::black_box;
use std::time::Instant;

const P: i64 = 1_000_000_007;

fn fold(h: i64, v: i64) -> i64 {
    (h * 31 + v % P + P) % P
}

fn kernel(rounds: i64, seed: i64) -> i64 {
    let v: Vec<i64> = (0..10_000).collect();
    let mut h = seed;
    for _ in 0..rounds {
        let scale = h % 1000 + 1;
        let s: i64 = v
            .iter()
            .map(|x| x * scale)
            .filter(|x| x % 3 == 0)
            .map(|x| x / 3)
            .sum();
        h = fold(h, s);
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
