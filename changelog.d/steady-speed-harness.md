### Changed
- **The interpreter's speed against Rust is measured steady.** `scripts/wj/interp_vs_rust.wj` times ten chained iterations inside one process, leaves the first three out as warm-up, refuses rows whose results or timings do not hold, and gives a verdict only from two machines.
