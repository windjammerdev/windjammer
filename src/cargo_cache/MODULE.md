# src/cargo_cache/

## Purpose
Central Cargo target directory outside project repos so artifacts are shared across projects.

## Inputs/Outputs
In: target kind. Out: a path and configured `Command`s.

## Invariants
- Reads the cache-location env vars; keep such reads here rather than in core code.

## Owns
Cache root and cargo command setup.

## Never decides
Compilation.

## Allowed imports
Layer `driver`. May import: every module in a lower layer (support < syntax < resolve < types < ownership < ir < backend < tooling). No known violations.
Contract: docs/MODULE_MAP.toml; enforced by tests/architecture.rs.

- `crate_version`: the `version` of every generated crate is `0.1.0+wj<hash of its directory>`; cargo identifies a root package in the shared target by name and version only, so same-named crates (directories with one name, every test crate) must differ there (pilot 6 finding 1). Gate: tests/run_identity_test.rs.

- `machine` (the size budget): one ceiling for every cache root on the machine, never one per root (each checkout or CI lane may have its own root through `WJ_CARGO_TARGET_ROOT`; a hundred roots that each fit a budget filled a disk). Every `wj` invocation registers its root in the index under the platform cache directory (`machine/roots/<hash>.json`: path, last use, measured size) and, when no GC started within the day (`machine/last-gc`), starts a detached `wj cache gc-daily`; the command never waits for it and prints nothing (one line per GC in `machine/gc.log`). The GC holds `machine/gc.lock` (a std file lock, the same on every OS), removes roots unused for 7 days, `test-scratch` entries idle for 24 hours and one-off directories (`histscrub*`, marked directories) idle for 7 days, then sums all roots and evicts least recently used first until the sum fits: whole roots, and the last one trimmed (scratch, then whole cargo units through `evict`, then stores). Budget: `[cache] max_gib` in `~/.wj/config.toml`, else the smaller of 10% of the disk and 50 GiB; there is no environment variable and no per-root budget. Ownership is a marker, never a name: wj writes `.wj-root` into a root it creates or finds empty (`owned::claim`, at the start of every command), and only a marked root is collected whole; any other directory `WJ_CARGO_TARGET_ROOT` names is used and reported by `wj cache status`, and of it only the cargo trees wj marked are counted and collected (every directory wj builds in gets one, so a marked tree proves nothing about the rest), whatever `run` or `meta` it holds. Inside a marked root only what wj writes is removed (`owned`), and no symbolic link is ever followed (not when listing, sizing or dating, and the trash is a real directory or is remade). Every `wj` command leases its root from start to end (`lease`: `.wj-leases/<pid>-<n>.lease`, rewritten every 30 s, dead after 5 minutes without a heartbeat, no process table; plus a shared lock on `.wj-leases/lock`). The GC decides "in use" when it acts, not when it first looks: it takes the root's lock exclusively (`lease::quiesce`), looks for heartbeats, held tree locks and cargo output or `test-scratch` written within the hour, renames what goes into `<root>/.wj-trash`, releases the lock and only then deletes; the next GC empties a trash a dead GC left. A root from before the index that nothing uses again is registered with `wj cache gc --adopt <dir>`, which takes the directory whole and so asks for proof (the marker, or wj's `.last_reclaim` stamp or a marked cargo tree together with a top level holding only names wj writes) and dates it by its own files (`owned::last_activity`). Gate: tests/cache_machine_gc_test.rs.

- `evict` (the unit evictor the budget uses inside a cargo tree): evicts only at the granularity cargo can rebuild: a whole `incremental/<session>` directory, or a whole unit (`.fingerprint/<name>-<hash>`, `build/<name>-<hash>` and every `deps/` file with that hash, removed together), least recently used first. It never deletes a single file from `build/` or `deps/` (that leaves cargo's fingerprints saying "fresh" over missing `bindgen.rs`, rlibs, linker inputs). It sweeps only a tree carrying the `.wj-cache-root` marker, which wj writes into the trees it creates (`cargo-target/shared`, `verify`); a compiler's own `debug/` / `release/` and any directory wj did not create have none and are never touched. Gate: tests/cargo_cache_evict_test.rs.

- `active::serialize_builds`: `wj test` owns the verify tree (exclusive std `File::lock` on `.wj-build.lock`, the same on every OS; taken after the `.wj-active` hold and before `reclaim`, and a locked build lock counts as held for prune; no lock, no cargo) from its first compile to its last doc test. Cargo releases its own build lock before the unit and doc tests run, and every generated test crate shares the hash of its `windjammer-runtime` copy, so a concurrent cargo that finds that unit stale deletes the rlib the first run's `rustdoc --test` is about to name. `scripts/stress_test_crate_builds.sh` reproduces the loss (`extern location ... does not exist`); gate: tests/cargo_cache_active_test.rs.

- `build_profile::own_bin_names`: the `[[bin]]` names of a run work directory carry its identity, because the version above separates build units but not the final executable path (`<profile>/<bin name>`). `wj build` keeps its documented names and holds `hold_final_executables` until it has copied the executable. Gate: tests/run_exe_identity_test.rs.

- `entries`: directories of content-addressed `<key>.json` entries shared by checkouts (`analysis/`, `verdicts/`, `reports/`: what to attach to a compiler bug report, src/cli/backend_refusal.rs). Writers hold the directory's shared lock; `wj cache prune` skips a held directory and drops entries older than 30 days. Gate: tests/shared_analysis_cache_test.rs.

## Entry points
`cache_root`, `target_dir(kind)`, `configure_cargo_command`, `apply_lean_build_env` (src/cargo_cache/mod.rs); `machine::{register, gc, daily, status, lease_root}` (the machine-wide index and GC behind `wj cache gc` and `wj cache status`); `build_profile::{apply_fast_dev_env, executables_from_cargo_json, publish_executables}` (the dev profile and documented-binary-location step shared by `wj build` and `wj run --compiled`).

## Tests
Inline unit tests in src/cargo_cache/mod.rs; tests/cargo_cache_evict_test.rs, tests/cargo_cache_active_test.rs, tests/cache_machine_gc_test.rs.
Run: `cargo test --release --test all <filter>`; architecture rules: `cargo test --release --test all architecture`.
