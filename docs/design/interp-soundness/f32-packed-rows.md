---
status: current
last_verified: d627bca747e4
---
# Soundness: a vector of structs with f32 fields as packed rows

`Packed::Rows` (`src/interpreter/rowpack.rs`, held by `src/interpreter/vecbody.rs`) is the packed representation of
section 7 of [interp-struct-vec-loops.md](../interp-struct-vec-loops.md) for the shapes that gain most from it: structs
with at least one `f32` field. The elements are one flat buffer. An `f32` field takes four bytes at a fixed offset in its
row, and machine code loads, computes and stores it as an `f32`.

Before, the same field was an 8-byte `f64` carrier inside a boxed value, in a field array of its own per element. Each
operation on it was a widening, an `f64` operation and a narrowing, and each entry of a unit walked all elements to list
their addresses. That list was the larger cost: it was paid again on every call of a small function.

**Claim.** The representation is not observable. Whatever reads an element, a field or a nested struct of a packed vector
gets the value the unpacked vector would give, bit for bit, and whatever a program writes is what a later read finds.

## Which vectors are packed

`kinds::row_layout` decides from the shape the unit was compiled for: every field is an `f32`, `f64`, `bool` or an integer
of at most 64 bits, or a struct of such fields one level down, and at least one of them is an `f32`. Any other shape (a
string field, a vector, two levels of structs) keeps the table of addresses of [f32-rows.md](f32-rows.md) and
[nested-rows.md](nested-rows.md).

`RowPack::pack` then checks every element (`RowLayout::fits`), and packs all of them or none. An element fits when
building it again from its row gives the same element:

| condition | what it rules out |
|---|---|
| the struct's name, its `Copy` flag, its field names in order; the same for a nested struct | another type under the same shape |
| no destructor identity (`uid` 0) | an instance whose drop the program can see |
| every cell has exactly the layout's type tag | an open literal, another integer width, an `f64` under an `f32` name |
| an integer is in the range of its 64-bit cell | a value a wider type left there |
| an `f32` cell holds a value an `f32` holds (`f32_exact`) | the carriers of [f32-cell-rounded.md](f32-cell-rounded.md), such as 16777217.0 under the `F32` tag |

`f32_exact` keeps every NaN whose carrier `f32_bits_to_carrier` gives back, signalling ones included: a row holds the 32
bits, so a payload survives. An element someone else also holds may be packed. A struct has no identity in the language,
so the buffer is the copy that copy-on-write would have made at the first store.

## Reading and writing outside machine code

Only `vecbody.rs` knows the representation (`tests/vecbody_chokepoint_test.rs` keeps it so). Its doors are the ones the
packed scalar vectors already use:

- `get_value(i)` builds element `i` from its row. A caller that needs `&Vec<Value>` gets the unpacked cache, built once
  until the next write, which keeps it as the storage. After more elements were built one by one than the vector has, `get_value` builds the cache
  too, so a loop in the closure engine never costs more than a copy of the vector per write-free pass.
- A read of one field (`v[i].f`, `v[i].a.f`) by the closure engine (`element_field` in `resolved/expr.rs`) or through a
  place (`Place::read`) reads the cell, not the element. The names are looked up in the layout, so a path that is no cell
  of it takes the general way, with the walker's own errors.
- A write goes to the cell or the row when the value fits it (`set_cell`, `set_value`, `push_value`), else the body is
  unpacked for good and the value is stored in the element. Which of the two happens is not visible.
- `pop`, `truncate`, `swap` and `clear` work on the rows. Everything else that needs a slice (`sort`, `insert`, `remove`,
  `reverse`) unpacks through `DerefMut`.
- A write to a vector whose unpacked cache is built makes the cache the storage, so a program that alternates whole-vector
  reads with writes unpacks once and not once per write. A vector unpacked four times that way is not packed again
  (`MAX_UNPACKED`). Neither is visible: the elements are the same in both forms.
- Building a view never frees rows. One vector under two names of a loop unit (`mix(w, w)`) has a view per name, and
  `row_build` drops no view, so `pack_rows` leaves rows where they are, also when it refuses the vector for the limit.
  They are freed only by a write through a helper, which drops every view first
  (`tests/engine_parity/jit_f32_rows_alias_unpacked.wj`).
- Every write moves `gen`, which is what a mirror of the vector watches ([vecinline.md](vecinline.md)).

## Reading and writing in machine code

A row view of a packed vector is the address of row 0 and the length (`row_build_packed` in `jit/rows.rs`). Building it is
O(1) once the vector is packed. The cell of `v[i].a.f` is at `base + i * stride + offset`, one address computation for a
nested field too. `kinds::float_bits` is the one encoding of an `f32` in the spill buffer and in helper arguments: its 32
bits, zero-extended.

**Why a store in place is the walker's store.** The view exists only when the local owns the body alone (`Rc::get_mut`), so
there is nothing to copy. The rows have no inner owners at all: the two other levels of ownership the table of addresses has to
check are gone. The value stored has the cell's type, because `row_store_ok` admits only values whose `retag` leaves the
type of the cell, and an `f32` register always holds an `f32`. Mutant `rowpackshare` builds the view of a shared body, and
the other holder then sees the writes.

**Lifetime.** The view is keyed and cleared like every other row view ([hoist.md](hoist.md)): a closure-run statement, a push
and every helper store clear it. That matters here for one reason more, since those may unpack the vector and free the
buffer. A reader's view does not move `gen`; a writer's does (`RowPlan::writes`, set while the unit is lowered).

**Entry.** `class_of_is` compares a packed body's layout with the one of the shape the unit was compiled for, so a unit is
never entered with rows of another layout.

## One rounding or two

Operations on `f32` values are now Cranelift `F32` operations, where the walker computes in `f64` and rounds. The two agree
bit for bit, and this is a theorem and not an assumption about the machine: for `+`, `-`, `*`, `/` and `sqrt` with operands
of `p` bits of precision, rounding first to at least `2p + 2` bits and then to `p` bits gives the correctly rounded result.
Here `p` is 24 and an `f64` has 53. It holds for subnormal results as well, because an `f64` holds every sum, difference and
product of two `f32`s of that size exactly or with bits to spare. The remainder stays the walker's `f64` one, whose result
is an `f32`.

One case is not argued, as before: which payload an operation on two NaNs keeps.

A signalling NaN is quieted by an operation in both. A move must not touch it: a load, a store and a copy move 32 bits; the
conversions between the carrier and the register (`carrier`, `narrow_exact`) put the quiet bit back where a NaN had none.

## The loop's own copy

A unit's outermost loop now gets the two copies of [hoist.md](hoist.md) when its rows are packed (`root_versioned` in
`jit/hoist.rs`): its preheader is the unit's entry and its copies leave through exits. Only packed rows qualify, because
their view can always be built there. A table of addresses is paid for by the accesses before it and could be missing at the
one moment that counts. The first unit of a loop
holds the fast copy alone (`lower::Hints::lean`), which halves the code to compile. Its preheader may fail: a vector that
cannot be packed or is shared, a bound beyond the length. Then it returns `NOT_ENTERED` before anything ran, `execute`
writes nothing back, the closures run on from the loop head, and the next entry compiles the unit once more with both
copies (`Unit::refused`). It happens once per unit. Only the time of compilation differs, never what an iteration does, and
the preheader's one effect, packing, is not visible. The switch `nofast-leanroot` (debug builds) compiles both at once.

Two facts of `jit/bounds_elide.rs` serve these loops:

- F7: a bound the unit was entered with, which nothing in the loop defines, is compared with the length once at the entry
  (mutant `bndfixed` accepts a bound that the loop moves).
- F8: `let n = v.len()` inside the fast copy is the length its views were checked with, for the views of `v` and no others
  (mutant `bndinslot` accepts another vector's).

## Tests

- `src/interpreter/vecbody.rs`: every element comes back bit for bit, each way an element can fail to fit, each write
  door compared with a plain vector.
- `cargo test --release --test f32_bits` compares the walker, the resolved engine at its default hotness and with every
  loop eager, and compiled Rust: `f32_packed_values.wj` (random and special bit patterns through every operation),
  `f32_packed_places.wj` (every way to reach a vector after it was packed), `f32_step_calls.wj`, and random kernels
  generated by the test.
- `the_f32_kernels_run_as_machine_code_on_packed_rows`: the counters `rowpack`, `hoisted` and `stepinline` on the scaling
  benchmark's two `f32` kernels.
- `tests/f32_stops/`: programs that index out of range, each breaking one condition of a proof. The mutants above are
  killed there, the rounding mutants (`f32noround`, `f32endround`, `f32nofold`, ...) in the table `F32_MUTANTS`.
- `f32_row_views_tagged.wj`, `f32_nested_rows_tagged.wj`, `jit_f32_cell_unrounded_tagged.wj` and
  `jit_f32_cell_nested_unrounded_tagged.wj` hold the programs of the older notes with a string field in the element, which
  keeps the table of addresses in use and its mutants killed.
