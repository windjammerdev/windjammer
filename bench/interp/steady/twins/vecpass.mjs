// A vector of 100,000 floats passed by value to a function that reads one element, `size` times; the seed sets the first
// element and the stride.
const P = 1000000007;
const fold = (h, v) => (h * 31 + (v % P) + P) % P;
const get = (v, i) => v[i];
function kernel(size, seed) {
  const v = [];
  for (let k = 0; k < 100000; k++) v.push((k + seed) % 1000);
  const stride = (seed % 1000) + 1;
  let s = 0;
  for (let c = 0; c < size; c++) s += get(v, (c * stride) % 100000);
  return fold(seed, s);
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
