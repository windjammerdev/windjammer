// Library sort: `size` pseudo-random integers from the seed, sorted by the standard library, every element folded in.
const P = 1000000007;
const fold = (h, v) => (h * 31 + (v % P) + P) % P;
function kernel(size, seed) {
  const v = [];
  let x = seed;
  for (let i = 0; i < size; i++) {
    x = (x * 1103515 + 12345) % 2147483648;
    v.push(x % 1000003);
  }
  v.sort((a, b) => a - b);
  let h = seed;
  for (const e of v) h = fold(h, e);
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
