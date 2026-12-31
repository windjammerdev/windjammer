// JSON: the text of an array of `size` objects built from the seed, parsed, walked and written out again; every id and the
// length of the new text are folded in.
use serde_json::Value;
use std::hint::black_box;
use std::time::Instant;

const P: i64 = 1_000_000_007;

fn fold(h: i64, v: i64) -> i64 {
    (h * 31 + v % P + P) % P
}

fn kernel(size: i64, seed: i64) -> i64 {
    let mut text = String::from("[");
    for i in 0..size {
        if i > 0 {
            text.push(',');
        }
        let id = (i + seed) % 100_003;
        text.push_str(&format!(
            "{{\"id\":{id},\"name\":\"item{id}\",\"tags\":[{},{}]}}",
            id % 5,
            id % 7
        ));
    }
    text.push(']');
    let doc: Value = serde_json::from_str(&text).unwrap();
    let mut h = seed;
    for item in doc.as_array().unwrap() {
        h = fold(h, item["id"].as_i64().unwrap());
    }
    fold(h, serde_json::to_string(&doc).unwrap().len() as i64)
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
