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
| Rust twins | `rustc -O --edition 2021` on `bench/economics/twins/<kernel>.rs`, and on `bench/interp_vs_rust/twins/matmul.rs`, same CPU protocol, median of 5 |
| Python | 3.13.5 |
| Node | v24.17.0 |
| rustc | 1.100.1 |
| Load at start | 4.9 (1-minute) |
| Quiet-machine note | The harness did not mark the run noisy. |

**Interpreted** is `wj run --interpret --engine resolved`, the default engine of
`wj run`. **Compiled** is the same `.wj` file built with `wj build --no-cargo`
and `rustc -O` (or `cargo build --release` when the program needs the runtime
crate). **Rust** is the hand-written twin in `bench/economics/twins/`, not the
compiled Windjammer output. `scripts/interp_compare.sh` prints that compiled
column under the heading `rust`; this page keeps the two apart.
`matmul` is the exception in location: its twin sits next to the kernel at
`bench/interp_vs_rust/twins/matmul.rs`.

Every timed program had to print the same stdout as the tree walker. A missing
twin, or a compile that produced no binary, is `n/a`.

## CPU seconds

| Kernel | Interpreted | Compiled | Rust | Python | Node |
|---|---:|---:|---:|---:|---:|
| `agent_loop` | 0.0107 | 0.0027 | n/a | 0.0223 | 0.0312 |
| `closures` | 0.0087 | 0.0028 | 0.0024 | 0.0409 | 0.0445 |
| `fib30` | 0.0119 | 0.0052 | 0.0050 | 0.1315 | 0.0405 |
| `hashmap` | 0.0104 | 0.0065 | 0.0045 | 0.0517 | 0.0387 |
| `loop5m` | 0.0150 | 0.0044 | 0.0061 | 0.9094 | 0.0427 |
| `matmul` | 0.0370 | 0.0054 | 0.0034 | 0.3054 | 0.0422 |
| `nbody` | 0.0217 | 0.0056 | 0.0030 | 0.1162 | 0.0433 |
| `sieve` | 0.0144 | 0.0052 | 0.0044 | 0.3419 | 0.0444 |
| `startup` | 0.0067 | n/a | n/a | 0.0222 | 0.0332 |
| `strings` | 0.0146 | 0.0123 | 0.0045 | 0.0670 | 0.0375 |
| `structs` | 0.0326 | 0.0045 | 0.0026 | 0.1617 | 0.0387 |
| `vecpass` | 0.0074 | 0.0040 | 0.0023 | 0.0257 | 0.0352 |

`startup` is `bench/interp/startup/hello.wj`. `agent_loop` is
`bench/interp/startup/agent_loop.wj`. `matmul` is
`bench/interp_vs_rust/matmul.wj`. The other kernels are `bench/interp/<kernel>.wj`.

## Interpreted Windjammer against each language

| Kernel | vs Rust | vs Python | vs Node |
|---|---:|---:|---:|
| `agent_loop` | n/a | 0.48x | 0.34x |
| `closures` | 3.62x | 0.21x | 0.20x |
| `fib30` | 2.38x | 0.09x | 0.29x |
| `hashmap` | 2.31x | 0.20x | 0.27x |
| `loop5m` | 2.46x | 0.02x | 0.35x |
| `matmul` | 10.88x | 0.12x | 0.88x |
| `nbody` | 7.23x | 0.19x | 0.50x |
| `sieve` | 3.27x | 0.04x | 0.32x |
| `startup` | n/a | 0.30x | 0.20x |
| `strings` | 3.24x | 0.22x | 0.39x |
| `structs` | 12.54x | 0.20x | 0.84x |
| `vecpass` | 3.22x | 0.29x | 0.21x |

On every kernel that has a Python or Node twin, the interpreter was faster than
that twin. Against the hand-written Rust twins it was 2.31x to 12.54x slower.

## Compiled Windjammer against each language

| Kernel | vs Rust | vs Python | vs Node |
|---|---:|---:|---:|
| `agent_loop` | n/a | 0.12x | 0.09x |
| `closures` | 1.17x | 0.07x | 0.06x |
| `fib30` | 1.04x | 0.04x | 0.13x |
| `hashmap` | 1.44x | 0.13x | 0.17x |
| `loop5m` | 0.72x | <0.01x | 0.10x |
| `matmul` | 1.59x | 0.02x | 0.13x |
| `nbody` | 1.87x | 0.05x | 0.13x |
| `sieve` | 1.18x | 0.02x | 0.12x |
| `startup` | n/a | n/a | n/a |
| `strings` | 2.73x | 0.18x | 0.33x |
| `structs` | 1.73x | 0.03x | 0.12x |
| `vecpass` | 1.74x | 0.16x | 0.11x |

Compiled Windjammer beat Python and Node on every kernel that produced a
binary. Against the hand-written Rust twins it was faster on `loop5m` (0.72x)
and slower on the other nine twins, from 1.04x on `fib30` to 2.73x on
`strings`. `startup` did not compile (`wj build: no output`).

## What is missing

| Kernel | Gap |
|---|---|
| `agent_loop` | No hand-written Rust twin. |
| `startup` | `wj build` wrote no output, so there is no compiled time. No hand-written Rust twin. |

## Reproduce

From the repository root, with a release `wj` on `PATH`:

```bash
scripts/interp_compare.sh "$(command -v wj)" --runs 5
```

That command prints walker, resolved, compiled, Python, and Node. The Rust
column on this page is a separate pass over the hand-written twins with
`rustc -O`. The readiness scorecard still reads `bench/interp/compare.json`
from a `--json` run of the same script; this page does not replace that file.
