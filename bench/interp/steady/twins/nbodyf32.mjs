// The nbody kernel in f32: every operation rounds to f32 (the Node twin uses Math.fround). The seed moves one body; every
// position and velocity is folded in, truncated at 1/1024.
const P = 1000000007;
const fold = (h, v) => (h * 31 + (v % P) + P) % P;
const fr = Math.fround;
function advance(b, dt) {
  const n = b.length;
  for (let i = 0; i < n; i++) {
    for (let j = i + 1; j < n; j++) {
      const dx = fr(b[i].x - b[j].x), dy = fr(b[i].y - b[j].y), dz = fr(b[i].z - b[j].z);
      const d2 = fr(fr(fr(dx * dx) + fr(dy * dy)) + fr(dz * dz));
      const mag = fr(dt / fr(d2 * fr(Math.sqrt(d2))));
      const mj = b[j].m, mi = b[i].m;
      b[i].vx = fr(b[i].vx - fr(fr(dx * mj) * mag));
      b[i].vy = fr(b[i].vy - fr(fr(dy * mj) * mag));
      b[i].vz = fr(b[i].vz - fr(fr(dz * mj) * mag));
      b[j].vx = fr(b[j].vx + fr(fr(dx * mi) * mag));
      b[j].vy = fr(b[j].vy + fr(fr(dy * mi) * mag));
      b[j].vz = fr(b[j].vz + fr(fr(dz * mi) * mag));
    }
  }
  for (const p of b) {
    p.x = fr(p.x + fr(dt * p.vx)); p.y = fr(p.y + fr(dt * p.vy)); p.z = fr(p.z + fr(dt * p.vz));
  }
}
const body = (x, y, z, vx, vy, vz, m) => ({ x: fr(x), y: fr(y), z: fr(z), vx: fr(vx), vy: fr(vy), vz: fr(vz), m: fr(m) });
function kernel(steps, seed) {
  const b = [body(0, 0, 0, 0, 0, 0, 39.47), body(4.84, -1.16, -0.10, 0.60, 2.81, -0.02, 0.037),
    body(8.34, 4.12, -0.40, -1.01, 1.82, 0.008, 0.011), body(12.89, -15.11, -0.22, 1.08, 0.86, -0.01, 0.0017),
    body(15.37, -25.91, 0.17, 0.97, 0.59, -0.03, 0.002)];
  b[1].x = fr(b[1].x + fr((seed % 1000) / 1024));
  const dt = fr(0.01);
  for (let s = 0; s < steps; s++) advance(b, dt);
  let h = seed;
  for (const p of b) for (const v of [p.x, p.y, p.z, p.vx, p.vy, p.vz]) h = fold(h, Math.trunc(v * 1024));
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
