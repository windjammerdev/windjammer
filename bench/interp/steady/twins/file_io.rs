// File work: `size` lines written to a file under the directory in the last argument, read back, split and summed, the file
// removed. The seed shifts the numbers; every line is folded in.
use std::fs;
use std::hint::black_box;
use std::time::Instant;

const P: i64 = 1_000_000_007;

fn fold(h: i64, v: i64) -> i64 {
    (h * 31 + v % P + P) % P
}

fn kernel(size: i64, seed: i64, dir: &str) -> i64 {
    let path = format!("{dir}/wj_ivr_file_io.txt");
    let mut body = String::new();
    for i in 0..size {
        body.push_str(&format!("{i},{}\n", (i * 3 + seed) % 1000));
    }
    fs::write(&path, body).unwrap();
    let text = fs::read_to_string(&path).unwrap();
    let mut h = seed;
    for line in text.lines() {
        let parts: Vec<&str> = line.split(',').collect();
        h = fold(h, parts[1].parse().unwrap());
    }
    fs::remove_file(&path).unwrap();
    h
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let iters: i64 = args[1].parse().unwrap();
    let size: i64 = args[2].parse().unwrap();
    let mut seed: i64 = args[3].parse().unwrap();
    let dir = &args[4];
    for k in 1..=iters {
        let t0 = Instant::now();
        seed = black_box(kernel(black_box(size), black_box(seed), dir));
        let ns = t0.elapsed().as_nanos();
        eprintln!("ITER_NS {k} {ns} {seed}");
    }
    println!("{seed}");
}
