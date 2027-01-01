// Rust twin of bench/interp_vs_rust/matmul.wj: 120x120 integer matrix multiply on flat vectors.
fn main() {
    let n = 120;
    let mut a = Vec::new();
    let mut b = Vec::new();
    for i in 0..n * n {
        a.push(i % 13 + 1);
        b.push(i % 7 + 2);
    }
    let mut c = Vec::new();
    for r in 0..n {
        for col in 0..n {
            let mut s = 0;
            for k in 0..n {
                s += a[r * n + k] * b[k * n + col];
            }
            c.push(s);
        }
    }
    let mut tr = 0;
    for d in 0..n {
        tr += c[d * n + d];
    }
    println!("{} {}", tr, c[n * n - 1]);
}
