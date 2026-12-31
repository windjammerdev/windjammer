// A counting loop with a branch: `rounds` passes over 5,000,000 integers, each pass offset by the checksum so far.
const P = 1000000007;
const fold = (h, v) => (h * 31 + (v % P) + P) % P;
function pass(offset) {
  let total = 0;
  for (let i = 0; i < 5000000; i++) {
    const x = i * 3 + offset;
    if (x % 7 === 0) total += x; else total -= 1;
  }
  return total;
}
function kernel(rounds, seed) {
  let h = seed;
  for (let r = 0; r < rounds; r++) h = fold(h, pass(h % 1000));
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
