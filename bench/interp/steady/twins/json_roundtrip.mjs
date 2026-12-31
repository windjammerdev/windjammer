// JSON: the text of an array of `size` objects built from the seed, parsed, walked and written out again; every id and the
// length of the new text are folded in.
const P = 1000000007;
const fold = (h, v) => (h * 31 + (v % P) + P) % P;
function kernel(size, seed) {
  let text = "[";
  for (let i = 0; i < size; i++) {
    if (i > 0) text += ",";
    const id = (i + seed) % 100003;
    text += `{"id":${id},"name":"item${id}","tags":[${id % 5},${id % 7}]}`;
  }
  text += "]";
  const doc = JSON.parse(text);
  let h = seed;
  for (const item of doc) h = fold(h, item.id);
  return fold(h, JSON.stringify(doc).length);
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
