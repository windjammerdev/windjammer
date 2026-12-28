// Game-style entity update: `frames` frames over 1,000 structs with f32 fields and nested positions, moved with `for` and
// bounced off the walls with an index loop. The seed shifts the starting velocities; every entity is folded in, truncated
// at 1/64.
const P = 1000000007;
const fold = (h, v) => (h * 31 + (v % P) + P) % P;
const fr = Math.fround;
function make(n, seed) {
  const v = [];
  for (let i = 0; i < n; i++) {
    const vx = fr(fr(fr((i + seed) % 7) * fr(0.25)) - fr(0.75));
    const vy = fr(fr(fr((i + seed) % 5) * fr(0.5)) - fr(1.0));
    v.push({ pos: { x: fr(i % 97), y: fr(i % 89) }, vel: { x: vx, y: vy }, hp: fr(100.0) });
  }
  return v;
}
function integrate(v, dt) {
  for (const p of v) {
    p.pos.x = fr(p.pos.x + fr(p.vel.x * dt));
    p.pos.y = fr(p.pos.y + fr(p.vel.y * dt));
  }
}
function bounce(v) {
  for (let i = 0; i < v.length; i++) {
    const e = v[i];
    if (e.pos.x > 96.0) { e.pos.x = fr(192.0 - e.pos.x); e.vel.x = -e.vel.x; }
    if (e.pos.x < 0.0) { e.pos.x = -e.pos.x; e.vel.x = -e.vel.x; }
    if (e.pos.y > 88.0) { e.pos.y = fr(176.0 - e.pos.y); e.vel.y = -e.vel.y; }
    if (e.pos.y < 0.0) { e.pos.y = -e.pos.y; e.vel.y = -e.vel.y; }
    e.hp = fr(fr(100.0 - fr(fr(100.0 - e.hp) * 0.5)) - 0.25);
  }
}
function kernel(frames, seed) {
  const v = make(1000, seed);
  const dt = fr(0.1);
  for (let f = 0; f < frames; f++) {
    integrate(v, dt);
    bounce(v);
  }
  let h = seed;
  for (const p of v) for (const x of [p.pos.x, p.pos.y, p.hp]) h = fold(h, Math.trunc(x * 64));
  return h;
}

const [iters, size, seed0] = process.argv.slice(2).map(Number);
let seed = seed0;
for (let k = 1; k <= iters; k++) {
  const t0 = process.hrtime.bigint();
  seed = kernel(size, seed);
  const ns = process.hrtime.bigint() - t0;
  console.error(`ITER_NS ${k} ${ns} ${seed}`);
}
console.log(`${seed}`);
