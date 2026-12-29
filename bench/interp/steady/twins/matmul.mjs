// Integer matrix multiply on flat vectors: size x size, entries shifted by the seed, every element of the product folded in.
const P = 1000000007;
const fold = (h, v) => (h * 31 + (v % P) + P) % P;
function kernel(n, seed) {
  const shift = seed % 1000;
  const a = [], b = [];
  for (let i = 0; i < n * n; i++) {
    a.push((i + shift) % 13 + 1);
    b.push((i + shift) % 7 + 2);
  }
  let h = seed;
  for (let r = 0; r < n; r++) {
    for (let col = 0; col < n; col++) {
      let s = 0;
      for (let k = 0; k < n; k++) s += a[r * n + k] * b[k * n + col];
      h = fold(h, s);
    }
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
