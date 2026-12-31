---
status: current
last_verified: d627bca747e4
---
# Soundness: typed 64-bit integers, `u64` and `usize` included (`resolved/typed.rs`)

## What was slow
The closure engine runs integer expressions of a statically known width without building a `Value` (`ICode`), but only
for widths whose every value fits an `i64`. `u64` and `usize` were left out, so the integers most loops are made of (a
length, an index, a counter the solver types `usize` because it meets one) went through `Value::Int(i128, Usize)`, the
generic operators and, for `let n = v.len()`, a boxed local. A counter whose literal stays open (`let mut i = 0` that
never meets a `usize`) was typed already.

## The change
1. A typed integer is a 64-bit **word** read by its static width (`IntTy::number_of`): `u64`/`usize` as an unsigned
   pattern, the other widths sign-extended. It is the encoding machine code uses (`jit/kinds.rs`). A typed slot still
   holds the walker's `Value::Int(number, width)`, so islands, closures, failure locals and machine-code entry read the
   value they always read. Counter: `wordslot`.
2. A call of a function returning `u64`/`usize` is a typed integer when every value it yields is one of that width
   (below). Counter: `wordcall`.
3. `x.len()` is a typed `usize` when the declared type of the local `x` is a string, vector, array or builtin map or set,
   and no user type has a `len` method. Counter: `lentyped`.
4. `v[i]` with a local `v` and a typed `i` reads the element in place. Counter: `elemread`.
5. `s.push_str("${a},${b}")` whose arguments are typed integers writes them straight into `s`. Counter: `fmtint`.

## Why it is observationally the walker
**A word names one number per width; the walker's integers may lie outside their width.** `coerce` keeps the number of a
value bound to a declared type of another width: `fn f(a: i64) -> usize { a }` called with -1 yields `Int(-1, Usize)`,
and the program goes on with -1 (compiled code refuses it or adds a cast). No `usize` word is -1. So an expression may be
typed `u64`/`usize` only when every value it can yield is a number of that width:

- a literal, a cast (`as` wraps into the target) and a builtin length are;
- a binding or a `return` with a declared width takes a word only when the source width encodes every one of its numbers
  alike under the target (`typed::binds`, `IntTy::same_word`); an open literal goes through `coerce`, which range-checks
  or wraps it. Anything else stays a `Value`. A `u8`/`u16`/`u32` does not bind to a `u64`/`usize`: its slot holds a
  sign-extended word and may hold a negative number (`fn f(a: i64) -> u32 { a }` with -1), which the unsigned reading
  would turn into 2^64 - 1. The same rule keeps such operands, and a `u32` range bound under a `usize` counter, off the
  unsigned operators (`word_int_mixed.wj`);
- an operator's result is range-checked by its width, except the bit operations, which the walker does not check
  (`-1 | x` keeps -1 under the width of `x`): those are typed only when both operands are unsigned numbers
  (`typed::result_ty`);
- a call's value is when each argument of an integer parameter is typed and binds to it (otherwise the call may run in
  the walker, on a number outside the parameter's width) and the callee's body is a typed one, whose tail and returns all
  bind (`Cx::call_is_word`, `Interpreter::returns_word`). The callee is compiled at that point; a function already being
  compiled is not known, so its calls stay `Value`s, except a direct recursion, which is assumed typed and compiled again
  without the assumption when the body turns out not to be. A `return` inside a walker construct makes the body untyped
  (`Cx::note_walker_code`).

**Operators.** Two operands encoded alike use the checked `i64` or `u64` operation; a literal constant takes the other
side's width first, as `IntTy::unify` gives the result. Everything else (operands encoded differently, an overflow, a zero
divisor, a shift count out of range) calls the walker's `int_binary` with the two numbers, so the value or the panic is
the walker's. Comparisons of operands encoded differently compare the numbers.

**`v[i]` in place.** The walker reads `v`, then evaluates `i`, then indexes. The two are swapped only when `i` is built
from locals, literals, operators and casts, which cannot change `v` (`elem_local`). A receiver that holds no vector, a
box in use, a lock guard and an index out of bounds take the generic path with the same two values.

**`push_ints`.** The arguments are built from locals and literals, so evaluating them changes nothing, and displaying an
integer cannot fail. They are all evaluated before the string is touched: one that panics leaves the string as it was,
and a receiver that turns out to hold no string takes the generic call as if nothing had run.

## Tests
`typed_arithmetic_is_the_walkers`, `typed_comparisons_are_the_walkers` and `typed_negation_is_the_walkers` compare every
operator on every pair of widths at their edges with the walker's operator; `tests/engine_parity/word_int_*.wj` are run by
both engines (values above 2^63, index loops, one program per panic, and `word_int_mixed.wj` for numbers outside their
width); `tests/interpreter_word_ints_test.rs` counts the paths, runs generated programs and proves the binding rules are
load-bearing (mutants `wordcallany`, `wordletany`, `wordretany`); the counters are in
`tests/interpreter_fast_paths_test.rs`.
