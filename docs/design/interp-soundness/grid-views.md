---
status: current
last_verified: e52ddf5b538b
---
# Soundness: reading and writing `v[i][j]` in place (`grid.rs`), and variables that start as a literal

Matrix code is `s += a[i][k] * b[k][j]` in a loop whose sum starts as `let mut s = 0.0`. Both halves used to keep it out of
machine code: an element of an element had no form there, so each access was a closure-engine statement, and a variable
whose first value is an untyped literal changed its type at the loop's back edge, so the outer loops were refused.

## Grid views

A unit that indexes a `Vec` of `Vec`s of one scalar type (`Elem::Row`, `kinds.rs`) keeps, per vector, a table with an entry
per row: the address of the row's packed elements, how many may be read, how many may be written (`GridRow`). An entry
starts empty, both counts 0. The access loads the entry, compares the inner index with the count and then loads or stores
one element; when a comparison fails it calls `grid_get` or `grid_set`, which does what the walker does and then fills the
entry. Nothing is scanned: a row costs one helper call, and emptying a table is paid from a credit each helper call adds
to, so a grid of many short rows cannot cost more than its accesses.

1. Bounds. Both comparisons are unsigned, so a negative index, an index past the end and an empty table all go to the
   helper, and the helper fails as the walker does, before anything is stored. The count is the row's own length, so rows
   may differ in length. (mutant `gridbound`)
2. Lifetime. An entry holds an address, so it must go before the storage it names moves or is freed. The rows are held by
   the outer vector, and nothing can write to that vector or to a row except closure code or a runtime helper:
   - closure code: `around` empties the tables before it runs a statement or a call (mutant `gridstale`);
   - `grid_set`: when it had to copy a level (copy-on-write) or found the row unpacked, it empties every table, because
     another table may name the storage it replaced;
   - `index_set` and `push`: the vector they write is flat. It can only be a row when the local that names it is a
     projection into another value (an `edit` parameter lent `m[i]`), and then the tables go (`clear_grids_behind`; mutant
     `gridalias` has no observable program since `edit`: lending a row beside its grid to one call is WJ0219). A
     vector a local holds itself is not a row of anything: a row copied into a local shares its storage with the grid, and
     the store copies it for the local first, which leaves the grid's storage where it is;
   - `field_set`, `index_field_set`, `index_nested_set`, `map_insert_general`: the store may copy a struct that holds a
     grid, so the tables go.
   The tables are never used by another run: `execute` starts each run with every table absent.
3. Sharing. A row may be held twice: `[[0.0; n]; n]` makes `n` references to one row, and a copy of a grid shares all of
   them. Reading a shared row in place is reading the same bits. Writing needs both levels to be uniquely owned, so an entry
   is writable only when `grid_set` has just made them so; machine code stores nothing through an entry a read filled. The
   owner count cannot grow afterwards without closure code, which empties the tables. (mutant `gridshared`)
4. What is stored. A store in place writes the bits of what the walker's `retag` makes of the value: the row's packing has
   the unit's element type (`writable`), so the old element has it too, and `Lo::retag` is the walker's rule for it. A
   value `retag` leaves with another type goes to the helper. A narrow or `f32` element keeps its carrier: the packing and a
   register hold the same 64 bits.
5. Literal rows. A row built from literals is packed as untyped literals, and its bits are those of `f64` or `i64`. A program
   has one element type for all rows, so in a unit compiled for `f64` elements a literal row is read as `f64`. It is
   writable only once its packing has the type itself.
6. The unpacked copy a reader may have made of a packed row (`VecBody::values`) is dropped by the same door every raw writer
   uses, `packed_mut`; closure code that could make a new one empties the tables.

`usize`, `u64` and 128-bit rows are never packed, so their accesses stay calls of the helper.

## Literal starts

`let mut s = 0` followed by `s += v[i]` gives `s` the type of `v[i]` at the first addition; at the loop head the variable is
an untyped literal on one path and an `i64` on the other. When a unit is refused for that reason, `note_widths` records the
typed side for the variable's `let` (or, for a local the unit is entered with, its slot), and the unit is lowered again with
the literal bound at that width. Each round records at least one new variable, so the rounds end.

- The walker's variable is a literal until the first typed store. The two differ in nothing the program prints: a literal
  takes the other operand's type in every operation, literal arithmetic that a typed value would refuse (an overflow of the
  typed width) can only come from literals, and the solver has already given the literal the same width in the compiled
  program.
- `retag` checks that the literal fits the width, as the walker's does, and a literal that does not fit leaves the unit.
- For a local the unit is entered with no check is possible (there is no statement to resume at), so only the changes that
  need none are made: a 64-bit width for an integer, any float width (`widened_live`).

## Elements that are converted when they are stored

`v.push(i)` on a `Vec<int>` where `i` is a `usize` counter stores `i as i64` in the compiled program (NUM-USIZE-TO-INT,
[ADR-0028](../../adr/0028-usize-class-in-the-numeric-solver.md)). The interpreter stored the `usize` itself: `v[0] - 5` then
failed with an overflow the compiled program does not have, and such a vector was never packed. Both engines and machine
code now convert the argument where the solver published the conversion (`compiled_facts.rs`, stored widths).

## Pinned by

`tests/engine_parity/jit_grid_*.wj`, `jit_matmul_nested.wj`, `jit_literal_starts.wj`, `stored_usize_converts.wj` (`cargo test
--release --test engine_parity`); `machine_code_grid_loops_match_the_walker` and `matrix_loops_run_as_machine_code`
(`--test jit_loops`); counters `gridrow`, `gridview`, `litwidth` (`--test fast_paths`); the mutants above in
`every_corpus_check_is_load_bearing` (debug builds).
