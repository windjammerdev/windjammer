// n-body (5 bodies): f64 arithmetic over a Vec of structs mutated in place, `size` steps. The seed moves one body; every
// position and velocity is folded in, truncated at 1/1024.
const P = 1000000007;
const fold = (h, v) => (h * 31 + (v % P) + P) % P;
function advance(b, dt) {
  const n = b.length;
  for (let i = 0; i < n; i++) {
    for (let j = i + 1; j < n; j++) {
      const dx = b[i].x - b[j].x, dy = b[i].y - b[j].y, dz = b[i].z - b[j].z;
      const d2 = dx * dx + dy * dy + dz * dz;
      const mag = dt / (d2 * Math.sqrt(d2));
      const mj = b[j].m, mi = b[i].m;
      b[i].vx -= dx * mj * mag; b[i].vy -= dy * mj * mag; b[i].vz -= dz * mj * mag;
      b[j].vx += dx * mi * mag; b[j].vy += dy * mi * mag; b[j].vz += dz * mi * mag;
    }
  }
  for (const p of b) { p.x += dt * p.vx; p.y += dt * p.vy; p.z += dt * p.vz; }
}
const body = (x, y, z, vx, vy, vz, m) => ({ x, y, z, vx, vy, vz, m });
function kernel(steps, seed) {
  const b = [body(0, 0, 0, 0, 0, 0, 39.47), body(4.84, -1.16, -0.10, 0.60, 2.81, -0.02, 0.037),
    body(8.34, 4.12, -0.40, -1.01, 1.82, 0.008, 0.011), body(12.89, -15.11, -0.22, 1.08, 0.86, -0.01, 0.0017),
    body(15.37, -25.91, 0.17, 0.97, 0.59, -0.03, 0.002)];
  b[1].x = b[1].x + (seed % 1000) / 1024;
  const dt = 0.01;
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
