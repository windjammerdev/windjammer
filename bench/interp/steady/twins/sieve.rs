// Sieve of Eratosthenes: 45 sieves of about `size` flags; the checksum so far moves the limit of the next one,
// and every prime found is folded in.
use std::hint::black_box;
use std::time::Instant;

const P: i64 = 1_000_000_007;

fn fold(h: i64, v: i64) -> i64 {
    (h * 31 + v % P + P) % P
}

fn sieve(n: usize, seed: i64) -> i64 {
    let mut flags = vec![true; n];
    let mut h = seed;
    for i in 2..n {
        if flags[i] {
            h = fold(h, i as i64);
            for j in (i * i..n).step_by(i) {
                flags[j] = false;
            }
        }
    }
    h
}

fn kernel(size: i64, seed: i64) -> i64 {
    let mut h = seed;
    for _ in 0..45 {
        h = sieve((size + h % 1000) as usize, h);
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
