// The control Node twin of the planted rows: every iteration lasts 130 ms.
const P = 1000000007;
function kernel(size, seed) {
  let h = seed;
  for (let i = 0; i < size; i++) h = (h * 31 + i) % P;
  return h;
}
const [iters, size, seed0] = process.argv.slice(2).map(Number);
let seed = seed0;
for (let k = 1; k <= iters; k++) {
  const t0 = process.hrtime.bigint();
  seed = kernel(size, seed);
  const used = Number(process.hrtime.bigint() - t0) / 1e6;
  await new Promise((done) => setTimeout(done, 130 - used));
  const ns = process.hrtime.bigint() - t0;
  console.error(`ITER_NS ${k} ${ns} ${seed}`);
}
console.log(`${seed}`);
