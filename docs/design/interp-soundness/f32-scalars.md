---
status: current
last_verified: d627bca747e4
---
# Soundness: f32 scalars in machine-code units (stage F1 of [interp-f32-units.md](../interp-f32-units.md))

An `f32` local, parameter or temporary is a unit scalar: `Ty::Flt(FloatTy::F32)`. The code is `ty_of` and `from_code` in
`src/interpreter/resolved/jit/kinds.rs` and `flt`, `cast`, `coerce`, `retag`, `method`, `literal` in
`src/interpreter/resolved/jit/lower_expr.rs`. The claim: a unit computes, for every f32 construct it accepts, the same
64 bits the walker's `Value::Float(f64, F32)` would hold, so the value a unit hands back is the walker's value.

## Registers and carrier

An f32 value in a unit is a Cranelift `F32` (stage F6 of the design). The walker's payload is the carrier: the f32 value
widened to an `f64`, or for a NaN the pattern `value::f32_bits_to_carrier` builds (sign, all-ones exponent, the 23-bit
payload shifted left by 29). The two correspond one to one on the values an f32 holds. Spill slots, the OSR buffer, exits
and helper arguments carry the 32 bits of the register, zero-extended (`kinds::float_bits`, `float_of`).

A walker value under the `F32` tag may be a carrier no f32 equals ([f32-cell-rounded.md](f32-cell-rounded.md) lists the
producers). Such a value does not enter a unit: `ty_of` and `ty_is` refuse it (`rowpack::f32_exact`), so the closures run
the statement or the loop with the value as it is.

## Rounding points

`N(x)` is `fdemote(x)`: `cvtsd2ss` on x86_64, `fcvt` on aarch64, the instruction rustc emits for the walker's own
`x as f32`. `N'(x)` is the same with a NaN's quiet bit kept as it was (`narrow_exact`), the image of
`value::round_f32_carrier`. Each row is the walker's formula and the unit's lowering of it.

| construct | walker | unit |
|---|---|---|
| `a op b`, `op` in `+ - * /`, result type f32 | `ops::float_binary`: round both operands, compute in f64, round the result | `fadd`/`fsub`/`fmul`/`fdiv` on F32, an open literal operand through `N` first |
| `a % b` | the same around the f64 `%` | `N(rt::fmod(a, b))` on the widened operands |
| comparison | the f64 comparison of the rounded operands | `fcmp(cc, a, b)` on F32 |
| an integer literal operand | `i as f64`, then an operand like any other | `fcvt_from_sint F64`, then `N` as an operand |
| `-x` | `-f`, no rounding | `fneg` |
| float literal the compiled program types `f32` | `Interpreter::float_literal`: `f as f32 as f64` | the walker's value as an `f32const` (`float_literal_at`) |
| `16777217_f32` | `i as f32 as f64` | the same constant, computed at lowering |
| `x = <open literal>` with `x: f32` (`retag`) | `n as f32 as f64` | `N(v)` |
| `x = <integer literal>` with `x: f32`, `let x: f32 = <integer literal>` | `n as f32 as f64`: one rounding | `fcvt_from_sint F32 (n)` |
| `let x: f32 = <float>` (`coerce`) | `round_f32_carrier` | `N'(v)`, or `v` when it is an f32 |
| `sqrt abs floor ceil trunc round` | `fl(f64 function)`: `round_f32_carrier` of the result | the F32 instruction (`sqrt` rounds once, the others are exact); `round` is `rt::round` (half away from zero), never Cranelift's `nearest` |
| `i as f32`, any integer width | `i as f32 as f64`: ONE rounding | `fcvt_from_sint F32 (i)`, `fcvt_from_uint` for `u64`/`usize`; never through F64, which rounds twice |
| `x as f32`, `x` an f64 or an open literal | `f as f32 as f64` | `N(v)` |
| `x as f32`, `x` an f32 | identity on a NaN, else `f as f32 as f64` | `v` |
| `x as f64`, `x` an f32 | the payload; a NaN gets the quiet bit (bit 51) | `fpromote(v)`, which quiets a NaN |
| `x as iN/uN` | truncation, saturation, NaN to 0, on the payload | the f64 cast lowering on the widened value |

Why the f64 computation gives the f32 result: for `+ - * /` and `sqrt` the f64 result of f32 operands, rounded to f32, is
the correctly rounded f32 result (f64 has more than 2 x 24 + 2 significant bits), and `%` is exact in both widths. This
is what makes the walker agree with compiled Rust, and it is the same argument that lets the unit use the single F32
instruction ([f32-packed-rows.md](f32-packed-rows.md), "One rounding or two").

A multiply followed by an add cannot fuse: the lowering never emits `fma`, and Cranelift does not contract.

**`Val.r32`** marks an f32 that is known not to be a signalling NaN: the result of an operation, of a conversion, a folded
constant. Widening such a value to its carrier is the plain `fpromote`; any other goes through `carrier`, which keeps a
signalling NaN signalling.

## NaN, infinity, -0.0, subnormals

- Float operations do not trap, so f32 adds no exit and no guard. Division by zero and overflow give the IEEE
  infinity or NaN; `fdemote` overflows to infinity as `as f32` does.
- `-0.0` is a value like any other: `fneg` flips the sign bit, and comparisons use the ordinary `fcmp`, where `-0.0 == 0.0`.
- Subnormals: neither the interpreter nor a unit sets flush-to-zero or denormals-are-zero, and they share the thread's
  control register.
- A NaN that is only moved keeps its bits. A variable copy, `let x: f32 = y`, `-x` (`fneg`), `abs` (`fabs`, which is
  exact) and `x as f32` on an f32 move the 32 bits, so a signalling NaN stays signalling
  (`f32::from_bits(0x7f800001)` comes back as `0x7f800001`).
- Arithmetic on a NaN quiets it, in the walker and in the unit, through the same instructions. When both operands are
  NaNs with different payloads, which payload survives is not argued (Cranelift may order the operands of `fadd`/`fmul`
  differently from the interpreter binary); the f64 units have the same exposure, and Rust does not define it. The
  parity programs print an arithmetic NaN as a flag, not as bits.

## Comparisons

The condition codes are the f64 path's, on F32 operands: `Eq` ordered-equal, `Ne` unordered-or-not-equal, `Lt Le Gt Ge` ordered. With a
NaN operand every comparison is false except `!=`. Both operands are rounded first, so an open literal compares as its
f32 value (`near == 0.1` with `near` the f32 nearest 0.1 is true).

## Entry, exits, deopt

An f32 local enters a unit through the scalar classification of `osr::classify` (`ty_of`), as `Class::Scalar(Flt(F32))`,
and its payload is read with `kinds::bits`. Every exit (the end of the unit, a bail, a statement run by its closure
code) writes a live f32 variable back with `kinds::value`, which rebuilds the carrier of its 32 bits under the tag `F32`: the
same tag and the same payload, so the walker continues with the value it would have computed. A slot that is an f32 at
one entry and an f64 at another fails the class test and gets its own classification (or the loop does not enter),
as for any scalar type. After a closure-run statement the variable is reloaded with `kinds::bits`, which demands the
exact tag; another tag leaves the unit. Function units (`fnunit2.md`) read f32 parameters the same way.

## Decisions the design leaves open

- The design's lowering table was written when a literal could sit unrounded under the F32 tag (ledger L3). L3 is
  fixed, so the unit follows the walker as it is now: `retag` and the literal constant round. A variable needs no
  rounding as an operand: a carrier that is not an f32 never enters a unit.
- An f32 beside an f64 in one operation is refused (rustc rejects the program; the design says the same).
- The off switch is `nofast-f32units` (the design names it `f32`): the fast-path gate derives a switch from the counter's
  name, and one name for both keeps `the_firing_gate_notices_each_disabled_path` working.

## What stays refused

- Nothing about containers any more: f32 values in struct fields, vectors and maps are stage F2, argued in
  [f32-rows.md](f32-rows.md).
- Methods other than `sqrt abs floor ceil trunc round`: `min max clamp`, the transcendentals, `to_bits`, `from_bits`
  (stages F4 and F5).
- f32 mixed with f64 in one operation; `i128`/`u128` casts.

## Tests

- `tests/f32_parity/f32_jit_*.wj`, run by `cargo test --release --test f32_bits`: the walker, the resolved engine, the
  resolved engine with every loop eager in machine code and the compiled Rust program print the same bits, including
  the f64 widening of each result (the carrier itself).
- `tests/engine_parity/jit_f32_open_literals.wj`: open and integer literals beside an f32, engines only.
- Counter `f32units` in `tests/interpreter_fast_paths_test.rs`: the programs really run f32 units.
- Mutants (debug builds, `WJ_JIT_MUTANT`), each changing a parity program's output: `f32noround`, `f32endround`,
  `f32litcmp`, `f32nearest`, `f32operand`, `f32nofold`, `f32cast`. `f32noround` rounds a result toward zero; `f32endround`
  computes an expression in f64 and rounds once where it is stored.
