// String building: `size` interpolated numbers pushed onto a buffer that restarts past 1,000 bytes; the length of every
// full buffer is folded in. The seed sets the first number.
const P = 1000000007;
const fold = (h, v) => (h * 31 + (v % P) + P) % P;
function kernel(size, seed) {
  let s = "";
  let h = seed;
  for (let i = 0; i < size; i++) {
    s += `${(i + seed) % 1000},`;
    if (s.length > 1000) {
      h = fold(h, s.length);
      s = "";
    }
  }
  return fold(h, s.length);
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
