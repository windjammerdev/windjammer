// Iterator chains with closures: `rounds` passes of map / filter / map / sum over 10,000 integers, each pass scaled by the
// checksum so far.
const P = 1000000007;
const fold = (h, v) => (h * 31 + (v % P) + P) % P;
function kernel(rounds, seed) {
  const v = Array.from({ length: 10000 }, (_, i) => i);
  let h = seed;
  for (let r = 0; r < rounds; r++) {
    const scale = (h % 1000) + 1;
    const s = v.map((x) => x * scale).filter((x) => x % 3 === 0).map((x) => x / 3).reduce((a, x) => a + x, 0);
    h = fold(h, s);
  }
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
