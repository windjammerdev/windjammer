// Game-style entity update: `frames` frames over 1,000 structs with f32 fields and nested positions, moved with `for` and
// bounced off the walls with an index loop. The seed shifts the starting velocities; every entity is folded in, truncated
// at 1/64.
use std::hint::black_box;
use std::time::Instant;

const P: i64 = 1_000_000_007;

fn fold(h: i64, v: i64) -> i64 {
    (h * 31 + v % P + P) % P
}

struct Vec2 {
    x: f32,
    y: f32,
}

struct Entity {
    pos: Vec2,
    vel: Vec2,
    hp: f32,
}

fn make(n: i64, seed: i64) -> Vec<Entity> {
    (0..n)
        .map(|i| Entity {
            pos: Vec2 {
                x: (i % 97) as f32,
                y: (i % 89) as f32,
            },
            vel: Vec2 {
                x: ((i + seed) % 7) as f32 * 0.25 - 0.75,
                y: ((i + seed) % 5) as f32 * 0.5 - 1.0,
            },
            hp: 100.0,
        })
        .collect()
}

fn integrate(v: &mut [Entity], dt: f32) {
    for p in v {
        p.pos.x += p.vel.x * dt;
        p.pos.y += p.vel.y * dt;
    }
}

fn bounce(v: &mut [Entity]) {
    for e in v {
        if e.pos.x > 96.0 {
            e.pos.x = 192.0 - e.pos.x;
            e.vel.x = -e.vel.x;
        }
        if e.pos.x < 0.0 {
            e.pos.x = -e.pos.x;
            e.vel.x = -e.vel.x;
        }
        if e.pos.y > 88.0 {
            e.pos.y = 176.0 - e.pos.y;
            e.vel.y = -e.vel.y;
        }
        if e.pos.y < 0.0 {
            e.pos.y = -e.pos.y;
            e.vel.y = -e.vel.y;
        }
        e.hp = 100.0 - (100.0 - e.hp) * 0.5 - 0.25;
    }
}

fn kernel(frames: i64, seed: i64) -> i64 {
    let mut v = make(1000, seed);
    for _ in 0..frames {
        integrate(&mut v, 0.1);
        bounce(&mut v);
    }
    let mut h = seed;
    for p in &v {
        for x in [p.pos.x, p.pos.y, p.hp] {
            h = fold(h, (x * 64.0) as i64);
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
