// Sieve of Eratosthenes: 45 sieves of about `size` flags; the checksum so far moves the limit of the next one,
// and every prime found is folded in.
const P = 1000000007;
const fold = (h, v) => (h * 31 + (v % P) + P) % P;
function sieve(n, seed) {
  const flags = [];
  for (let k = 0; k < n; k++) flags.push(true);
  let h = seed;
  for (let i = 2; i < n; i++) {
    if (flags[i]) {
      h = fold(h, i);
      for (let j = i * i; j < n; j += i) flags[j] = false;
    }
  }
  return h;
}
function kernel(size, seed) {
  let h = seed;
  for (let r = 0; r < 45; r++) h = sieve(size + (h % 1000), h);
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
