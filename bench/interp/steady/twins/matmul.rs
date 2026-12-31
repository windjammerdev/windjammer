// Integer matrix multiply on flat vectors: size x size, entries shifted by the seed, every element of the product folded in.
use std::hint::black_box;
use std::time::Instant;

const P: i64 = 1_000_000_007;

fn fold(h: i64, v: i64) -> i64 {
    (h * 31 + v % P + P) % P
}

fn kernel(n: i64, seed: i64) -> i64 {
    let shift = seed % 1000;
    let a: Vec<i64> = (0..n * n).map(|i| (i + shift) % 13 + 1).collect();
    let b: Vec<i64> = (0..n * n).map(|i| (i + shift) % 7 + 2).collect();
    let n = n as usize;
    let mut h = seed;
    for r in 0..n {
        for col in 0..n {
            let mut s = 0;
            for k in 0..n {
                s += a[r * n + k] * b[k * n + col];
            }
            h = fold(h, s);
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
