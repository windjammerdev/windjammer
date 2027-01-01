# Interpreter, compiled Windjammer, Rust, Python, and Node

Recorded comparison of the `bench/interp` kernels. Times are child CPU seconds
(user + sys), median of 5 runs. A ratio below `1.00x` means the Windjammer side
was faster than the language in that column.

| Item | Value |
|---|---|
| Date | 2026-12-31 |
| Commit | `28d91b8d6acb5b7339e238def2cd2bfaa67030bd` (`next/v0.50.0`) |
| Compiler | `wj 0.50.0+196de96e03` (release) |
| Command | `scripts/interp_compare.sh "$(command -v wj)" --runs 5` |
| Rust twins | `rustc -O --edition 2021 bench/economics/twins/<kernel>.rs`, same CPU protocol, median of 5 |
| Python | 3.13.5 |
| Node | v24.17.0 |
| rustc | 1.100.1 |
| Load at start | 13.7 (1-minute) |
| Quiet-machine note | The harness marked the run noisy: peak pageouts 647/s. Treat the seconds as approximate. |

**Interpreted** is `wj run --interpret --engine resolved`, the default engine of
`wj run`. **Compiled** is the same `.wj` file built with `wj build --no-cargo`
and `rustc -O` (or `cargo build --release` when the program needs the runtime
crate). **Rust** is the hand-written twin in `bench/economics/twins/`, not the
compiled Windjammer output. `scripts/interp_compare.sh` prints that compiled
column under the heading `rust`; this page keeps the two apart.

Every timed program had to print the same stdout as the tree walker. A missing
twin, or a compile that produced no binary, is `n/a`.

## CPU seconds

| Kernel | Interpreted | Compiled | Rust | Python | Node |
|---|---:|---:|---:|---:|---:|
| `agent_loop` | 0.0113 | 0.0026 | n/a | n/a | 0.0330 |
| `closures` | 0.0095 | 0.0027 | 0.0032 | 0.0429 | 0.0433 |
| `fib30` | 0.0132 | 0.0056 | 0.0058 | 0.1368 | 0.0416 |
| `hashmap` | 0.0124 | 0.0064 | 0.0055 | 0.0526 | 0.0414 |
| `loop5m` | 0.0169 | 0.0050 | 0.0077 | 0.9006 | 0.0448 |
| `matmul` | 0.0385 | 0.0037 | n/a | n/a | 0.0443 |
| `nbody` | 0.0226 | 0.0037 | 0.0044 | 0.1168 | 0.0430 |
| `sieve` | 0.0147 | 0.0053 | 0.0058 | 0.3569 | 0.0450 |
| `startup` | 0.0067 | n/a | n/a | 0.0219 | 0.0324 |
| `strings` | 0.0149 | 0.0116 | 0.0059 | 0.0647 | 0.0382 |
| `structs` | 0.0330 | 0.0034 | 0.0039 | 0.1624 | 0.0392 |
| `vecpass` | 0.0077 | 0.0028 | n/a | 0.0263 | 0.0352 |

`startup` is `bench/interp/startup/hello.wj`. `agent_loop` is
`bench/interp/startup/agent_loop.wj`. `matmul` is
`bench/interp_vs_rust/matmul.wj`. The other kernels are `bench/interp/<kernel>.wj`.

## Interpreted Windjammer against each language

| Kernel | vs Rust | vs Python | vs Node |
|---|---:|---:|---:|
| `agent_loop` | n/a | n/a | 0.34x |
| `closures` | 2.97x | 0.22x | 0.22x |
| `fib30` | 2.28x | 0.10x | 0.32x |
| `hashmap` | 2.25x | 0.24x | 0.30x |
| `loop5m` | 2.19x | 0.02x | 0.38x |
| `matmul` | n/a | n/a | 0.87x |
| `nbody` | 5.14x | 0.19x | 0.53x |
| `sieve` | 2.53x | 0.04x | 0.33x |
| `startup` | n/a | 0.31x | 0.21x |
| `strings` | 2.53x | 0.23x | 0.39x |
| `structs` | 8.46x | 0.20x | 0.84x |
| `vecpass` | n/a | 0.29x | 0.22x |

On every kernel that has a Python or Node twin, the interpreter was faster than
that twin. Against the hand-written Rust twins it was 2.19x to 8.46x slower.

## Compiled Windjammer against each language

| Kernel | vs Rust | vs Python | vs Node |
|---|---:|---:|---:|
| `agent_loop` | n/a | n/a | 0.08x |
| `closures` | 0.84x | 0.06x | 0.06x |
| `fib30` | 0.97x | 0.04x | 0.13x |
| `hashmap` | 1.16x | 0.12x | 0.15x |
| `loop5m` | 0.65x | 0.01x | 0.11x |
| `matmul` | n/a | n/a | 0.08x |
| `nbody` | 0.84x | 0.03x | 0.09x |
| `sieve` | 0.91x | 0.01x | 0.12x |
| `startup` | n/a | n/a | n/a |
| `strings` | 1.97x | 0.18x | 0.30x |
| `structs` | 0.87x | 0.02x | 0.09x |
| `vecpass` | n/a | 0.11x | 0.08x |

Compiled Windjammer beat Python and Node on every kernel that produced a
binary. Against the hand-written Rust twins it was faster on `closures`,
`fib30`, `loop5m`, `nbody`, `sieve`, and `structs`, and slower on `hashmap`
(1.16x) and `strings` (1.97x). `startup` did not compile (`wj build: no output`).

## What is missing

| Kernel | Gap |
|---|---|
| `agent_loop` | No Python twin (`bench/interp/startup/agent_loop.py` is absent). No economics Rust twin. |
| `matmul` | No Python twin next to `bench/interp_vs_rust/matmul.wj`. No economics Rust twin. |
| `startup` | `wj build` wrote no output, so there is no compiled time. No economics Rust twin. |
| `vecpass` | No economics Rust twin. |

## Reproduce

From the repository root, with a release `wj` on `PATH`:

```bash
scripts/interp_compare.sh "$(command -v wj)" --runs 5
```

That command prints walker, resolved, compiled, Python, and Node. The Rust
column on this page is a separate pass over `bench/economics/twins/*.rs` with
`rustc -O`. The readiness scorecard still reads `bench/interp/compare.json`
from a `--json` run of the same script; this page does not replace that file.
