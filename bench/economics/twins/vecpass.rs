// Rust twin of bench/interp/vecpass.wj: a large Vec<f64> built from literals, passed by
// shared slice to a function that only reads it, many times.
fn get(v: &[f64], i: usize) -> f64 {
    v[i]
}

fn main() {
    let mut v = Vec::new();
    for _ in 0..100_000 {
        v.push(1.5);
    }
    let mut s = 0.0;
    for c in 0..200 {
        s += get(&v, c);
    }
    println!("{}", (s * 2.0) as i64);
}
