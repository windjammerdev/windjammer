# Disk hygiene

Building a Rust-backed compiler is generous with disk: a release build of the workspace writes several gigabytes, and
a team of agents and worktrees multiplies that. This page is the whole policy, in one place, so a build machine stays
healthy without anyone watching it.

## The policy

1. **One shared cargo target.** Every build, in every worktree, writes to the same `CARGO_TARGET_DIR`. Default:
   `~/Library/Caches/windjammer/cargo-target` on macOS, `${XDG_CACHE_HOME:-~/.cache}/windjammer/cargo-target` on
   Linux. Override with `WJ_SHARED_TARGET`. Shared means warm: the second worktree to build reuses the first one's
   dependencies.
2. **No private targets.** A `target/` inside a worktree, or a `wt-*` / `cargo-target-*` cache next to the shared
   one, is a policy violation. The janitor flags it, and removes it once it is idle or its branch is merged.
3. **Build through the slot gate.** `scripts/slot_gate.sh <command...>` takes a build slot (default 3), checks the
   disk floor, and sets `CARGO_TARGET_DIR` to the shared target. It refuses (exit 4) when `CARGO_TARGET_DIR` points
   elsewhere inside a worktree.
4. **The janitor tidies what we create, and only that.** It removes our own idle build output and scratch. It sizes
   other tools' and other sessions' directories, and never deletes them.

## The compiler's own size budget

Nobody cleans up after `wj`. Everything it caches on a machine, in every cache root, stays under one budget: the
smaller of 10% of the disk and 50 GiB. The one way to change it is the user's configuration file:

```toml
# ~/.wj/config.toml
[cache]
max_gib = 20
```

The budget is for the machine, not for a cache root. Each checkout or CI lane can have a root of its own
(`WJ_CARGO_TARGET_ROOT`), and a hundred roots that each respect a budget still fill a disk. So every `wj` invocation
registers the root it uses in one index under the platform cache directory (`~/Library/Caches/windjammer/machine` on
macOS, `${XDG_CACHE_HOME:-~/.cache}/windjammer/machine` on Linux, `%LOCALAPPDATA%\windjammer\machine` on Windows),
and once a day the first `wj` command to notice starts a GC in the background. The command does not wait for it and
prints nothing about it; the GC writes one line to `gc.log` in the index directory, with the free disk space and
`warning=low-disk` when less than 50 GiB is free.

What the GC does, in order:

1. A cache root no `wj` command used for 7 days is removed whole.
2. In a root still in use, `test-scratch` entries nothing wrote to for 24 hours and one-off directories (`histscrub*`)
   idle for 7 days are removed.
3. The sizes of all roots are summed. While the sum is over the budget, the least recently used root is removed
   whole; the last root needed is trimmed instead: scratch first, then whole cargo units, then the other stores.

`wj cache status` lists every root with its size and last use, the total, the budget and the free disk, and deletes
nothing. `wj cache gc` runs the GC now; `wj cache gc --dry-run` shows what it would remove. Both print one warning
line when the disk has less than 50 GiB free.

A cache root from before `wj` kept this index registers the next time a `wj` command uses it. One that nothing will
use again (the cache of a deleted worktree) is registered by hand, once: `wj cache gc --adopt <dir>` (repeatable)
dates it by its own files, so a root idle for weeks goes in the same run. `--adopt` takes the directory whole, so it
asks for proof that all of it is wj's: the root marker, or else a sign that `wj` built there (the `.last_reclaim`
stamp every build through `wj` leaves at the top of its cache root, or a cargo tree carrying wj's `.wj-cache-root`
marker) and nothing at the top of the directory but names `wj` writes (its stores, `cargo-target`, `test-scratch`;
a file browser's `.DS_Store` or `Thumbs.db` does not count against it). One entry under any other name and the
directory is refused, with that entry named.

It is safe by construction:

- Ownership is a marker, never a name. `wj` writes `.wj-root` into a cache root it creates or finds empty, and
  only a marked root is collected whole. If `WJ_CARGO_TARGET_ROOT` names a directory that already held other things
  (a shared cache directory, a workspace), `wj` uses it but never marks it, however often it builds there. Of such
  a directory the GC counts and collects only the cargo trees under `cargo-target` that `wj` itself created and
  marked (`.wj-cache-root`); it never deletes anything else from it, whatever `run` or `meta` directories it holds.
  `wj cache status` lists it as not marked.
- A root in use is never touched. Every `wj` command, compiled or interpreted, leases its root from start to end: a
  file it rewrites every 30 seconds (`<root>/.wj-leases/`) and a shared lock next to it. A lease whose process was
  killed stops being rewritten and runs out after 5 minutes. A held tree lock, cargo output written within the hour
  and `test-scratch` written within the hour count as use too.
- In use is decided when the GC deletes, not when it first looks. It takes the root's lock exclusively, looks
  again, and only then moves things out; a command that starts at that moment waits the few renames this takes.
- Removal is a rename into `<root>/.wj-trash` followed by the delete. A GC that dies in between leaves the item whole
  in the trash and nothing half-deleted in the cache; the next GC empties the trash.
- No symbolic link is followed: a linked `test-scratch` or cargo tree is neither sized nor deleted through.
- One GC at a time: it holds a file lock on `gc.lock` in the index directory, and a second one steps aside.
- Inside a cargo tree it evicts only whole cargo units (a unit's `.fingerprint` directory, `build/` directory and
  `deps/` files together) or whole `incremental/` sessions, least recently used first. It never deletes a single file
  from `build/` or `deps/`: that leaves cargo believing a unit is fresh while its outputs (a build script's
  `bindgen.rs`, an `.rlib`, linker inputs) are gone.
- It deletes only what `wj` wrote: its own stores, and cargo trees that hold the `.wj-cache-root` marker. A compiler
  build (`cargo-target/debug`, `release`) and any directory wj did not create are reported by `wj cache status` and
  never deleted.

## Floors

| Free space | What happens |
|---|---|
| 40 GB | Comfortable. The watchdog tick may run `clean --apply` to stay here. |
| 28 GB | Build floor. The slot gate waits (up to `WJ_DISK_WAIT_SECS`, default 300) and then refuses to start a build. |
| 20 GB | Hard stop. No new heavy jobs anywhere until space returns. |

`WJ_DISK_FLOOR_GB` changes the build floor.

## Commands

The janitor is interpreted Windjammer. Run these from the repository root, with `WJ_ECOSYSTEM` pointing at your
checkout of the ecosystem packages (or the packages checked out at the repository root):

```
wj run --allow process --allow env.read scripts/wj/disk_janitor.wj -- report --worktree-root <dir>
wj run --allow process --allow env.read scripts/wj/disk_janitor.wj -- clean --dry-run --worktree-root <dir>
wj run --allow process --allow env.read scripts/wj/disk_janitor.wj -- clean --apply --worktree-root <dir> --scratchpad <dir>
wj run --allow process --allow env.read scripts/wj/disk_janitor.wj -- gate --floor-gb 28
wj run --allow process --allow env.read scripts/wj/disk_janitor.wj -- --selftest
```

- `report` lists the ten biggest users among the shared target, every worktree target, the cargo registry and the
  temp dirs, each classified `ours`, `other` or `unknown`. Other sessions' directories are sized, never opened.
- `clean` removes only: (a) worktree targets whose worktree is gone, whose branch is merged into `--base`, or which
  nothing wrote to for `--hours` (default 6); (b) `wj-*` directories we own in the temp dirs and the children of
  `--scratchpad`, idle for `--hours`; (c) private target caches, flagged as violations. Nothing that a
  cargo/rustc/rustdoc/rust-analyzer process has open or mentions on its command line is touched.
  `--purge-shared` also empties the shared target, and is refused (exit 4) while any cargo or rustc process runs.
- `gate` exits 1 when free space is below the floor; the slot gate uses it before each build.
- Exit codes: 0 ok, 1 gate below floor, 2 usage, 3 still below the floor after cleaning, 4 refused.
- Locations come from `--shared-target`, `--worktree-root`, `--scratchpad`, `--base` or `WJ_SHARED_TARGET`,
  `WJ_WORKTREE_ROOT`, `WJ_SCRATCHPAD`, `WJ_BASE_REF`. Nothing assumes where the repository is cloned.

The self-test builds a fixture tree in a temp dir and checks every keep and remove decision. It then removes the
in-use check and requires the fixture to fail: a gate that cannot fail proves nothing.

## Installing the slot gate

Put `scripts/slot_gate.sh` where your agents find their `slot` command (for example `cp scripts/slot_gate.sh
<bin-dir>/slot`; it finds the janitor next to itself in a checkout, or set `WJ_JANITOR_CMD`). It is shell because
the Windjammer slot gate hangs under `wj run --interpret` (repro: `wj run --interpret slot.wj -- echo hello`); the
reason is recorded in the file header.

## Mac and PC

| | Linux/PC build host | macOS |
|---|---|---|
| Stale target pruning | `cargo-sweep` | the janitor |
| Compile cache | `sccache` | none by default |
| Shared target | yes | yes |

`cargo-sweep` prunes build artifacts by age or toolchain, and `sccache` makes a rebuild after a purge cheap. Both are
worth having on a Mac too: `cargo install cargo-sweep sccache`, then `export RUSTC_WRAPPER=sccache`. The janitor and
the sweep do not conflict; run the sweep against the shared target when no build is running.
