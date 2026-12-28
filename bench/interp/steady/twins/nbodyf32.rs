// The nbody kernel in f32: every operation rounds to f32 (the Node twin uses Math.fround). The seed moves one body; every
// position and velocity is folded in, truncated at 1/1024.
use std::hint::black_box;
use std::time::Instant;

const P: i64 = 1_000_000_007;

fn fold(h: i64, v: i64) -> i64 {
    (h * 31 + v % P + P) % P
}

struct Body {
    x: f32,
    y: f32,
    z: f32,
    vx: f32,
    vy: f32,
    vz: f32,
    m: f32,
}

fn advance(bodies: &mut [Body], dt: f32) {
    let n = bodies.len();
    for i in 0..n {
        for j in i + 1..n {
            let dx = bodies[i].x - bodies[j].x;
            let dy = bodies[i].y - bodies[j].y;
            let dz = bodies[i].z - bodies[j].z;
            let d2 = dx * dx + dy * dy + dz * dz;
            let mag = dt / (d2 * d2.sqrt());
            let mj = bodies[j].m;
            let mi = bodies[i].m;
            bodies[i].vx -= dx * mj * mag;
            bodies[i].vy -= dy * mj * mag;
            bodies[i].vz -= dz * mj * mag;
            bodies[j].vx += dx * mi * mag;
            bodies[j].vy += dy * mi * mag;
            bodies[j].vz += dz * mi * mag;
        }
    }
    for b in bodies {
        b.x += dt * b.vx;
        b.y += dt * b.vy;
        b.z += dt * b.vz;
    }
}

fn body(x: f32, y: f32, z: f32, vx: f32, vy: f32, vz: f32, m: f32) -> Body {
    Body {
        x,
        y,
        z,
        vx,
        vy,
        vz,
        m,
    }
}

fn kernel(steps: i64, seed: i64) -> i64 {
    let mut bodies = vec![
        body(0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 39.47),
        body(4.84, -1.16, -0.10, 0.60, 2.81, -0.02, 0.037),
        body(8.34, 4.12, -0.40, -1.01, 1.82, 0.008, 0.011),
        body(12.89, -15.11, -0.22, 1.08, 0.86, -0.01, 0.0017),
        body(15.37, -25.91, 0.17, 0.97, 0.59, -0.03, 0.002),
    ];
    bodies[1].x += (seed % 1000) as f32 / 1024.0;
    for _ in 0..steps {
        advance(&mut bodies, 0.01);
    }
    let mut h = seed;
    for b in &bodies {
        for v in [b.x, b.y, b.z, b.vx, b.vy, b.vz] {
            h = fold(h, (v * 1024.0) as i64);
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
