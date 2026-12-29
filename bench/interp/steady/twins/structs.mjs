// Method calls on a small Copy struct: `size` steps of an accumulating vector, offset by the seed.
const P = 1000000007;
const fold = (h, v) => (h * 31 + (v % P) + P) % P;
class V2 {
  constructor(x, y) { this.x = x; this.y = y; }
  add(o) { return new V2(this.x + o.x, this.y + o.y); }
  dot(o) { return this.x * o.x + this.y * o.y; }
}
function kernel(size, seed) {
  const start = seed % 1000;
  let acc = new V2(start, 0);
  let s = 0;
  for (let i = 0; i < size; i++) {
    const v = new V2(i % 13, i % 7);
    acc = acc.add(v);
    s += acc.dot(v) % 1000;
  }
  return fold(fold(fold(seed, acc.x), acc.y), s);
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
