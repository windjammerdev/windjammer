# Benchmarks

Benchmark inputs and runners. Scorecard numbers belong in `docs/generated/measured.json` or a runner's
`results.json`, with the commit and command that produced them (see
[docs/CONTRIBUTING-docs.md](../docs/CONTRIBUTING-docs.md)). The interpreter comparison page below is a
recorded local run of that same kind: commit, command, and the table together.

- `rust_parity/`: Windjammer programs next to hand-written Rust equivalents with a runner (`run.py`) and report generator (`report.py`).
  `results.json` is the last recorded run of that runner; read it, do not retype it.
- `arenas/`: `std::arena` (ADR-0025) workloads: Rust runner comparing per-object allocation, `windjammer_runtime::arena` and
  `bumpalo`, plus compiled-Windjammer programs (`run_wj.py`). `results.json` is the last recorded run.
- Interpreter kernels: [`bench/interp/README.md`](../bench/interp/README.md) records one local run of
  `scripts/interp_compare.sh --runs 5` plus the hand-written Rust twins, with interpreted and compiled
  Windjammer each compared with Rust, Python, and Node. The scorecard still reads `bench/interp/compare.json`.
