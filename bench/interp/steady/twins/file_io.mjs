// File work: `size` lines written to a file under the directory in the last argument, read back, split and summed, the file
// removed. The seed shifts the numbers; every line is folded in.
import { readFileSync, rmSync, writeFileSync } from "node:fs";
const P = 1000000007;
const fold = (h, v) => (h * 31 + (v % P) + P) % P;
function kernel(size, seed, dir) {
  const path = dir + "/wj_ivr_file_io.txt";
  let body = "";
  for (let i = 0; i < size; i++) body += `${i},${(i * 3 + seed) % 1000}\n`;
  writeFileSync(path, body);
  const text = readFileSync(path, "utf8");
  let h = seed;
  for (const line of text.split("\n")) {
    if (line.length === 0) continue;
    const parts = line.split(",");
    h = fold(h, parseInt(parts[1], 10));
  }
  rmSync(path);
  return h;
}

const [iters, size, seed0] = process.argv.slice(2).map(Number);
const dir = process.argv[5];
let seed = seed0;
for (let k = 1; k <= iters; k++) {
  const t0 = process.hrtime.bigint();
  seed = kernel(size, seed, dir);
  const ns = process.hrtime.bigint() - t0;
  console.error(`ITER_NS ${k} ${ns} ${seed}`);
}
console.log(`${seed}`);
