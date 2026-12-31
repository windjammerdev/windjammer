// A vector of 100,000 floats passed by value to a function that reads one element, `size` times; the seed sets the first
// element and the stride.
use std::hint::black_box;
use std::time::Instant;

const P: i64 = 1_000_000_007;

fn fold(h: i64, v: i64) -> i64 {
    (h * 31 + v % P + P) % P
}

fn get(v: &[f64], i: i64) -> f64 {
    v[i as usize]
}

fn kernel(size: i64, seed: i64) -> i64 {
    let v: Vec<f64> = (0..100_000).map(|k| ((k + seed) % 1000) as f64).collect();
    let stride = seed % 1000 + 1;
    let mut s = 0.0;
    for c in 0..size {
        s += get(&v, c * stride % 100_000);
    }
    fold(seed, s as i64)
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
