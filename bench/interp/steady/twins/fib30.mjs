// Naive recursion: fib(size) with a base case shifted by the seed, so every call depends on it.
const P = 1000000007;
const fold = (h, v) => (h * 31 + (v % P) + P) % P;
function fib(n, base) {
  if (n < 2) return n + base;
  return fib(n - 1, base) + fib(n - 2, base);
}
const kernel = (n, seed) => fold(seed, fib(n, seed % 1000));

const [iters, size, seed0] = process.argv.slice(2).map(Number);
let seed = seed0;
for (let k = 1; k <= iters; k++) {
  const t0 = process.hrtime.bigint();
  seed = kernel(size, seed);
  const ns = process.hrtime.bigint() - t0;
  console.error(`ITER_NS ${k} ${ns} ${seed}`);
}
console.log(`${seed}`);
