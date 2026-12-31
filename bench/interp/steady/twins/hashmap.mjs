// HashMap counting: `size` updates over 10,007 keys, then every count read back in key order and folded in. The seed
// shifts the keys.
const P = 1000000007;
const fold = (h, v) => (h * 31 + (v % P) + P) % P;
function kernel(size, seed) {
  const m = new Map();
  for (let i = 0; i < size; i++) {
    const k = (i * 7919 + seed) % 10007;
    const c = m.has(k) ? m.get(k) : 0;
    m.set(k, c + (i % 5));
  }
  let h = seed;
  for (let j = 0; j < 10007; j++) if (m.has(j)) h = fold(h, m.get(j));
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
