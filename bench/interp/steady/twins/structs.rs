// Method calls on a small Copy struct: `size` steps of an accumulating vector, offset by the seed.
use std::hint::black_box;
use std::time::Instant;

const P: i64 = 1_000_000_007;

fn fold(h: i64, v: i64) -> i64 {
    (h * 31 + v % P + P) % P
}

#[derive(Clone, Copy)]
struct V2 {
    x: i64,
    y: i64,
}

impl V2 {
    fn add(self, o: V2) -> V2 {
        V2 {
            x: self.x + o.x,
            y: self.y + o.y,
        }
    }
    fn dot(self, o: V2) -> i64 {
        self.x * o.x + self.y * o.y
    }
}

fn kernel(size: i64, seed: i64) -> i64 {
    let start = seed % 1000;
    let mut acc = V2 { x: start, y: 0 };
    let mut s = 0;
    for i in 0..size {
        let v = V2 {
            x: i % 13,
            y: i % 7,
        };
        acc = acc.add(v);
        s += acc.dot(v) % 1000;
    }
    fold(fold(fold(seed, acc.x), acc.y), s)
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
