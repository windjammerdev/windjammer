---
status: proposal
last_verified: 87222beba2ce
---
# Std names by import: `print`, `assert` and the rest come from std

> **Proposal: not implemented.** What std provides is imported, functions included, and a short core that the syntax
> itself stands for is always there. Counts and results are those of `87222beba2ce` (`next/v0.50.0`) on Linux. The
> modules, codes and gates marked *new* do not exist yet. Every choice in section 10 was decided on 2026-12-29.

**In short.** Today a program can use about 40 functions and constructors, 15 std modules and more than 100 types and
traits without importing them, and nine lists in the compiler say which. The engines disagree about 19 of those types,
and `wj check` misses a misspelled std function when its module is not imported. Under this design every std name has
one rule: it is declared in std, a program imports it, and two meanings for one name are an error. Only the core
stays: the types whose values the syntax itself makes, which are the number types, `char`, `Vec`, `Option`, `Result`
and `HashMap`, with their constructors. It costs a new line in 3,015 of 4,327 `.wj` files, which `wj fix` can learn to
write.

## 1. What needs no import today

Each name was run without an import through `wj check`, the interpreter and a compiled build.

| group | names | today | files that rely on it |
|---|---|---|---|
| print | `print`, `println`, `eprint`, `eprintln`, `stdout`, `stderr` | work everywhere | 2,481 |
| asserts | `assert`, `assert_eq`, `assert_ne` and 16 more such as `assert_contains` | work everywhere | 553 |
| stops | `panic`, `todo`, `unreachable`, `unimplemented` | work everywhere | 52 |
| others | `debug`, `drop`, `format`, `dbg`, `vec` | `dbg` fails in the interpreter, `vec(x)` compiles only | 18 |
| std modules | `strings::trim(x)`, `math::`, `json::`, `time::`, `fs::` and at least 10 more | work everywhere, unchecked | 1 |
| hash types | `HashMap`, `HashSet` | work everywhere | 10 |
| other std types | `Rc`, `Arc`, `Cell`, `RefCell`, `Mutex`, `Duration`, `Instant`, `Ordering`, `BTreeMap`, `VecDeque`, `Path`, `Json`, `Regex` and more | `wj check` and the interpreter accept them, **the build refuses them** | 18 |
| core types | `Vec`, `Option`, `Result`, `Some`, `None`, `Ok`, `Err`, number types | work everywhere | most |
| `Box` | `Box` | works everywhere | 45 |
| traits | `Clone`, `Display`, `Iterator`, `Add` and 32 more | most work everywhere, the build refuses `Hash` | 35 |

`int`, `float`, `bool` and `string` are keywords of the lexer, not names, and are not part of this.

Because these names are not declarations:

* **`wj check` stays silent.** `strings::no_such("a")` is an error with `use std::strings` and accepted without it.
  `Duration::from_millis(5)` without an import passes `wj check` and stops the build.
* **An own name is not safe.** A program's own `fn assert` runs in the interpreter and is ignored when compiled.
* **They are not functions.** `let f = println` is refused, and `println("a", "b")` passes `wj check` and fails later.

## 2. Three ways to do it, and the one chosen

**Chosen: A, written imports** (2026-12-29). The comparison stays here as the reason.

| | A. written imports | B. an implied prelude, declared in std | C. today's globals, reserved |
|---|---|---|---|
| hello world | one `use` line more | unchanged | unchanged |
| where a name comes from | the file says it | std says it, the file does not | the compiler says it |
| a program's own `print` | allowed; an error only beside the import | needs a rule: silent, warning or error | always an error |
| adding a std function later | breaks nobody | breaks or silently changes programs that own the name | breaks programs that own the name |
| the function can be renamed, passed as a value, checked like any other | yes | yes | no |
| `.wj` files to change | 3,015 | 0 | 7 (an own `assert` or `println`) |
| lists left in the compiler | none | none | the list stays |

In all three the compiler still has to know what some declarations *do* (section 3). The difference is whether it
finds them by their name or by their declaration.

**A is the more consistent design.** It fits the goal that programs are explicit and mistakes are found at compile
time. Its price is the line in every file that prints. B removes the lists as well, but it hides where a name comes from
and its clash rule is weaker. C is the smallest change and leaves the cause in place.

A pure A is not practical. `[1, 2]` is a `Vec` and `int?` is an `Option`, so a file would have to import what its own
syntax produces. So **A holds for functions, modules, traits and most types, and B's mechanism serves only a small
core with no functions in it.**

## 3. The rules

1. **Declared.** Every name has one `pub` declaration in std. *New:* the modules `std::io` and `std::boxed` (both can
   be imported today, but std does not declare them) and `std::panic`.
2. **Imported.** A std function, module or type is in scope only through a `use`, also inside an inline `mod`, which
   does not inherit the file's imports today either.
3. **The core.** *New:* a `prelude` module in std, `pub use` lines that every module imports by itself. It holds only
   what the table below gives a reason for. A test lists its contents, so it cannot grow by accident.
4. **A clash is an error.** That holds for an own declaration beside an import of the same name, by name or by `*`. It
   holds for a program that declares a core name too: `T?` would still mean std's `Option` while `Option` means
   another. No case is left that needs a warning.
5. **Four names go away.** `format`, `vec` and `dbg` are spellings that [ADR-0039](../adr/0039-stdlib-one-way.md) and
   ADR-0014 already retire. `unimplemented` is the same as `todo`, and no file uses it.

### Why each core name is there

The core holds a type only when the language's own syntax makes values of it. Whoever uses only the syntax still meets
that type, in a signature, a pattern or an error message.

| core name | the syntax that makes one |
|---|---|
| `i8` to `i128`, `u8` to `u128`, `isize`, `usize`, `f32`, `f64` | a number literal, or `as` |
| `char` | the literal `'a'` |
| `Vec` | the literal `[1, 2]` |
| `HashMap` | the literal `{"a": 1}` |
| `Option`, `Some`, `None` | `T?` is an `Option`; the constructors are the only way to make one or match on it |
| `Result`, `Ok`, `Err` | `e?` takes one apart; the same for its constructors |

**No trait is in the core.** `+` applies `Add`, `"${x}"` applies `Display`, `for` applies `Iterator`, and none of that
needs a name in scope. The syntax needs no import; a program that writes the name does, in an `impl`, a bound or a
`dyn` type. The rule covers the 36 traits that the compiler accepts without an import today: the 15 in `PRELUDE_TYPES`
(`src/resolve/prelude.rs`) and 21 in `STD_TYPE_NAMES` (`src/check/semantic/checker.rs`). 35 files name one of them
without an import, all in this repository; section 11 has the command that lists them. `@derive(Clone)` and
`@auto(Clone)` are not such a use, and neither is calling a trait's method.

**`Box` is not either.** No syntax makes one, and a program that needs it, for a type that contains itself or for a
`dyn` value, writes the name. `HashSet` has no literal, so it is imported too.

**Importing a core name is allowed** and changes nothing. 232 files import `HashMap` today, and `wj fix` may drop the
line.

**An own `Box` becomes legal.** The Rust backend writes `Box` itself when a struct stores a function
(`on: fn(int) -> int`). Beside a program's own `struct Box` that code does not compile today. It has to write the full
path before `Box` leaves the core.

### What the compiler still has to know

Most of these functions become ordinary ones. A few need more than a signature can say today. Their std declaration
carries a marker (*new:* `@builtin("..")`), and the resolver hands every later stage the declaration, never the
spelling.

| declaration | what a plain function cannot do |
|---|---|
| `panic`, `todo`, `unreachable`, and `fail`, which stays in `std::test` | never return. There is no type for that: `-> !` does not parse |
| `assert`, `assert_eq`, `assert_ne` | evaluate the message only on failure (SPEC-INTR-002), and report the caller's line |
| `debug` | print the argument's source text and position |
| `print` and the streams | nothing. The marker only keeps the direct, faster output, and takes any value `${..}` can print, as today |
| `println("{}", x)`, `println!(..)`, `vec![..]` | take format strings and macro forms. These go with ADR-0039's removals, before the functions move |
| core types and `Box` | be the result of a literal, `?`, `T?`, `for` or an operator; `Box` also `*b` |

The other test asserts, `drop` and every module function need nothing: they are declared in std or the runtime today.

## 4. What a program looks like

Shown with today's names; under [ADR-0041](../adr/0041-printing-print-and-write.md) `println` becomes `print`.

```windjammer
use std::io::println

fn main() {
    println("hello")
}
```

```windjammer
use std::test::{assert_eq, assert_contains}

@test
fn totals_add_up() {
    assert_eq(total([1, 2]), 3)
    assert_contains(report(), "total 3")
}
```

```windjammer
use std::fs
use std::io::{println, stderr}

fn main() {
    match fs::read_to_string("notes.txt") {
        Ok(text) => println("${text.len()}"),
        Err(e) => stderr.println("cannot read: ${e}"),
    }
}
```

`wj eval '1 + 1'` and the REPL stay as they are: both already put a fixed set of imports in front of the text
(`PRELUDE` in `src/cli/eval.rs`), and that set gains `std::io`, `std::test`, `std::panic` and `std::boxed`. A program
piped into `wj run -` is a normal file and needs its imports.

A missing import names the line to add. Today the message for `min(1, 2)` offers `main` instead.

```text
error[WJ0002]: cannot find function `println` in this scope
  --> main.wj:2:5
  |
2 |     println("hello")
  |     ^^^^^^^ not imported
  = help: `println` is in std: add `use std::io::println`, or run `wj check --fix`
```

## 5. What breaks

Counted with the resolver: a name counts when nothing in the file declares or imports it.

| | files | need a new import | print | asserts | stops | types, traits | more than one new line |
|---|---|---|---|---|---|---|---|
| windjammer | 3,307 | 2,591 | 2,357 | 256 | 38 | 79 | 146 |
| windjammer-ecosystem | 559 | 287 | 99 | 187 | 9 | 4 | 14 |
| windjammer-ui | 130 | 18 | 8 | 10 | 0 | 0 | 0 |
| ambergate | 331 | 119 | 17 | 100 | 5 | 8 | 11 |
| **together** | **4,327** | **3,015** | **2,481** | **553** | **52** | **91** | **171** |
| programs inside Rust tests | 1,627 | 1,615 | 1,447 | 169 | 17 | 26 | 57 |
| examples in Markdown | 769 | 601 | 535 | 12 | 5 | 40 | 58 |

62 `.wj` files and 150 Markdown examples do not parse on purpose or are fragments, and are left out. The Rust tests
count only strings that call one of these functions.

* **The specification:** 281 of its 284 examples call one of these functions. A chapter's code block and its file in
  `tests/spec/` must change together, because a test compares them.
* **Output languages:** none needs work. A program that imports `println`, `assert_eq` and `HashMap` already runs
  compiled and as JavaScript, and its Go, TypeScript and WebAssembly code is generated without an error (not run).
* **The interpreter** does not have `std::io::println` yet; #214 adds it.
* **The core in numbers:** `Box` adds a line to 45 files and the traits to 35; 12 of these files needed none before. Two
  of the 35, `std/net/mod.wj` and `std/test/mod.wj`, do not parse alone and are not among the 4,327.
  Nine files write `HashMap` without an import and stay as they are. A program that may not declare a core name stops 8
  files, all in this repository: tests, an example and a script. No program declares its own `HashMap`.

## 6. Migration

Adding an import breaks nothing, so files can change before the rule does. And ADR-0041, accepted but not built,
rewrites the print calls in the same 2,481 files (`println` becomes `print`), with edition 2026 as its marker.

**Decided: one rewrite** (2026-12-29). `wj fix` renames the print calls, adds the imports and sets edition 2026, all in
one pass over a package. Done apart, most files would change twice, and the first pass would import a `println` that is
about to go. So the imports wait until the print change is built.

1. **Prepare, no change for users.** One list of always-available names, `use .. as` for every std name (#569), the
   clash errors (#540 for `*`, and the one for imports by name), `std::io` in the interpreter (#214), and `wj build`
   running `wj check`.
2. **Declare.** The three std modules, the prelude and the markers. The resolver returns the std declaration whether a
   name was imported or still came from the list, and every later stage reads that.
3. **Teach `wj fix`.** Today it can add one line, `use std::encoding`, found by text search. It has to ask the
   resolver, write one merged `use std::test::{..}` per module, inline modules included, leave own names alone, and
   change nothing on a second run. `--docs` covers Markdown. The programs inside Rust tests need the same pass over
   string literals.
4. **Rewrite, together with the print change.** Convert std, examples, docs and tests, then the other repositories. As
   ADR-0041 says, a package below edition 2026 no longer builds then. A missing import is only a warning for now (a new
   code), in every command, for the package being built only. A gate counts the files that still rely on the list, and
   the count may only fall.
5. **Refuse** at zero: a missing import becomes an error, and the lists are deleted.

### The pull requests, in order

| | pull request | waits for |
|---|---|---|
| 1 | `wj build` runs the checker of `wj check` | nothing; it settles the 34 programs that only `wj check` refuses |
| 2 | #619 as it stands | nothing |
| 3 | A method call on an unknown type is written as it stands, and such calls are counted (section 8) | #619 |
| 4 | One list of always-available names | nothing |
| 5 | #540, `*` import clashes | nothing |
| 6 | #569, `use .. as` for every std name | nothing |
| 7 | The clash error for an own name beside an import by name | #569, the fix it offers |
| 8 | #214, `std::io` in the interpreter | nothing |
| 9 | Generated Rust writes the full path of `Box` | nothing |
| 10 | std declares `io`, `panic`, `boxed` and the prelude, with the markers; every import of section 11 compiles; the resolver returns the std declarations | 4, 8 |
| 11 | `wj fix` writes the imports, the print calls and the edition in one pass | 10 |
| 12 | The warning for a missing import and the gate that counts, both switched on with 13 | 1, 10 |
| 13 | The print change of ADR-0041 and the rewrite of this repository, in one merge: older editions stop building there | 11, 12, a short queue |
| 14 | The rewrite of the other repositories | 13 |
| 15 | Refuse: the warning becomes an error, core names cannot be declared, the lists go | 5, 7, 9, 14 |

Refusing a call on an unknown type comes later, once every receiver has a type (ADR-0017).

**Open pull requests.** 226 are open; 37 change 164 existing `.wj` files and 162 change Rust tests. Do the rewrite
when the queue is short. Each branch runs the same `wj fix` on itself **before** it merges trunk, never after: a file
that mixes old `println` with new `print` can no longer be told apart (ADR-0041). Until step 5 a missing import is a
warning, so a branch that only lacks imports does not turn trunk red.

**`wj build` running the same checker as `wj check`** helps, and should come first. The warning and the error are then
written once and read the same everywhere; otherwise three front ends that already disagree on 19 types each need
them. It does not wait for this design. It has a cost of its own: at this commit `wj check` refuses 222 programs that
`wj build --no-cargo` generates. 188 are tests that exist to be refused, 34 are not.

## 7. How it fits the work under way

| work | effect of this design |
|---|---|
| one list of always-available names, with a warning for an own one | The list is step 1 here. The warning serves only until step 5, while a name can still come from the list. After that an own `println` is simply the program's, and an own `Option` is an error |
| the error for an own name beside an imported std name | Needed first. It becomes the clash rule for every std function |
| #540, `*` import clashes | Needed, unchanged. `use std::test::*` beside an own `assert` is its most likely case |
| #569, `use .. as` for every std name | Needed, unchanged. It is one of the two fixes the clash error offers, and it already renames `println` and the asserts when compiled |
| #214, `std::io` in the interpreter | Needed before anything can import `println` |
| #527, [heuristics to zero](heuristics-to-zero.md) | Its "always available" row shrinks to the core. The families that compare `"println"`, `"assert_eq"` or `"HashMap"` get a declaration to read |
| automatic import of `HashMap` and `HashSet` in generated Rust | Not needed any more |

## 8. A method call on a value whose type is not known

`x.collect()` means one thing on an iterator and another on a program's own type. When the Rust backend does not know
the type of `x`, something has to decide. Trunk goes by the method's name; #619 lets std's method stand only when no
other type the program can see declares that name.

**Imports do not settle this.** An import names a type or a function. A method is not imported, and a file can hold a
value whose type it never names (`text.lines()`). What imports do give is identity: a package's own `Task` is never
taken for std's. #619 compares the last part of a type's name there, so such a type is not counted as a second
declaration.

Measured with #619's compiler over the 2,360 programs and packages of this repository and windjammer-ui that build:
18,344 method calls, 553 of them (3%) on a receiver of unknown type, in 211 programs.

| rule | what it decides | what breaks |
|---|---|---|
| by name (trunk) | always std | a program's own method of that name is replaced. 14 of #619's 26 test programs fail, two with a wrong answer and no message |
| the only visible declaration (#619) | std for 269 of the 553 | nothing today. It assumes that the whole program is visible, and an unrelated type with a `collect` added later changes the call |
| **never pick: write the call as it stands (chosen)** | nothing. Rust's own type check finds the method by the real type | **one test program**, `collect_owned_from_unknown_receiver.wj`, with a compile error. Writing `let text: string = ..` in it fixes it. The generated Rust of 13 more programs changes: 6 print the same, 7 do not compile under either rule |
| refuse the call | the program has to state the type | 211 programs, most of them as clear as `t0.elapsed().as_nanos()` |

**Decided: never pick, then refuse** (2026-12-29). Not picking has no guess in it, and a wrong case is a compile error
instead of a different method. Refusing today would blame programs for what the compiler has not worked out yet. An
annotation is not always a way out either: in `v.sort_by(|a, b| a.cmp(b))` the compiled build does not accept a type
written on `a`. So:

1. merge #619, which is strictly better than trunk, and change its rule for unknown receivers to "write the call as it
   stands", there or in the next pull request;
2. count the 553 calls in the heuristics gate, where the number may only fall;
3. when the typed program of [ADR-0017](../adr/0017-semantic-ir-for-all-backends.md) gives every receiver a type,
   refuse what is left and ask for an annotation, in `wj check` and in every engine.

The packages of windjammer-ecosystem pin another compiler version and were not built for this count.

## 9. Earlier decisions this changes

* [ADR-0014](../adr/0014-surface-syntax-rust-isms.md): "An intrinsic is a name the language provides when nothing else
  binds it." That ends. How the calls are lowered stays.
* [ADR-0041](../adr/0041-printing-print-and-write.md): `stdout` and `stderr` are "reserved prelude names recognized as
  the receiver of these methods, not first-class values". The names and meanings stay, and they come from `std::io`.
* SPEC-INTR-009: "A user function or local with an intrinsic's name shadows it." Nothing is left to shadow. The
  opening of [intrinsics.md](../spec/intrinsics.md), "part of the language, not the library", is reversed.
* [heuristics-to-zero.md](heuristics-to-zero.md) already says "a new std name needs an import unless there is a strong
  reason". This applies that to the old names.

No document was found that weighed importing these functions and rejected it.

## 10. Decisions

All decided on 2026-12-29.

| # | choice | decision | cost |
|---|---|---|---|
| 1 | Written imports (A), an implied prelude (B) or reserved globals (C) | A, written imports | a new line in 3,015 files and in every new program that prints |
| 2 | May a program declare its own `Option` or another core name? | no, it is an error | 8 files rename a type |
| 3 | One rewrite together with ADR-0041, or imports first | one rewrite | imports wait until the print change is built |
| 4 | Where `panic`, `todo` and `unreachable` live | a new `std::panic`; the asserts stay in `std::test` | six files outside tests import `std::test` to use `assert` |
| 5 | A method call on a value of unknown type (section 8) | never guess: write the call as it stands, count such calls, refuse them once every receiver has a type | one test program gets a type annotation |
| 6 | Does `Box` stay in the core? | no, it is imported from `std::boxed` | a line in 45 files |
| 7 | Do the traits stay in the core? | no: the core holds only the types whose values the syntax makes, `HashMap` included | a line in 35 files |

## 11. The full list

The lists in the compiler: `PRELUDE_VALUES` and `PRELUDE_TYPES` in `src/resolve/prelude.rs`, `Intrinsic::ALL` in
`src/intrinsics/mod.rs`, `PRELUDE_TYPES` and `STD_TYPE_NAMES` in `src/check/semantic/checker.rs`, `STD_NAMES` in
`src/check/semantic/index.rs`, `RUNTIME_FUNCTIONS` in `src/stdlib_surface/test_asserts.rs`, the `io` row of
`src/stdlib_surface/std_modules.rs`, and the `HashMap` and `HashSet` lines of
`src/codegen/rust/program_generation.rs`.

*Files* are the `.wj` files of the four repositories that use the name without an import. *Plain* says whether an
ordinary std declaration is enough. Every name in the first table works in all three engines today unless the row says
otherwise.

| name | files | hard-coded or declared today | plain | comes from |
|---|---|---|---|---|
| `println` | 2,470 | intrinsic; runtime `io` | yes, marker for speed | `std::io` (gone with ADR-0041: `print`) |
| `print` | 29 | intrinsic; runtime `io` | yes, marker for speed | `std::io` |
| `eprintln` | 118 | intrinsic; runtime `io` | yes | gone with ADR-0041: `stderr.print` |
| `eprint` | 3 | intrinsic; runtime `io` | yes | gone with ADR-0041: `stderr.write` |
| `stdout`, `stderr` | 3, 8 | the parser, by spelling | no: a receiver, not yet a value | `std::io` |
| `stdin` | 2 | `STD_NAMES` | yes | `std::io` |
| `assert` | 384 | intrinsic; `std/test/mod.wj` | no: message only on failure | `std::test` |
| `assert_eq` | 489 | intrinsic; `std/test/mod.wj` | no: the same | `std::test` |
| `assert_ne` | 11 | intrinsic; `std/test/mod.wj` | no: the same | `std::test` |
| `assert_contains` | 79 | list; `std/test/mod.wj` | yes | `std::test` |
| `assert_gt`, `assert_lt`, `assert_ge`, `assert_le` | 6, 2, 1, 1 | list; `std/test/mod.wj` | yes | `std::test` |
| `assert_approx_eq`, `assert_in_range` | 5, 0 | list; `std/test/mod.wj` | yes | `std::test` |
| `assert_some`, `assert_none`, `assert_ok`, `assert_err` | 1 each | list; `std/test/mod.wj` | yes | `std::test` |
| `assert_starts_with`, `assert_ends_with`, `assert_empty`, `assert_not_empty`, `assert_length` | 0 | list; `std/test/mod.wj` | yes | `std::test` |
| `panic` | 47 | intrinsic | no: never returns | `std::panic` (*new*) |
| `todo`, `unreachable` | 3, 3 | intrinsic | no: never return | `std::panic` (*new*) |
| `unimplemented` | 0 | list | | removed: `todo` |
| `debug` | 5 | intrinsic | no: source text and position | `std::io`; `std::log::debug` is another function |
| `drop` | 10 | list | yes | `std::mem`, importable today |
| `format` | 3 | intrinsic | | removed: `"${x}"` |
| `dbg` | 0 | list; fails in the interpreter | | removed: `debug` |
| `vec` | 0 | intrinsic; `wj check` and the interpreter refuse `vec(x)` | | removed: `[..]` |
| std modules: `strings`, `math`, `json`, `time`, `fs`, `env`, `io`, `path`, `random`, `log`, `regex`, `csv`, `crypto`, `uuid`, `test`, .. | 1 | `STD_NAMES`; `std/*.wj` | yes | `use std::<module>` |
| `Some`, `None`, `Ok`, `Err` | most | list | core | always there |

| type or trait | files | today without an import | proposed |
|---|---|---|---|
| `i8` to `i128`, `u8` to `u128`, `isize`, `usize`, `f32`, `f64`, `char` | most | everywhere | core |
| `Vec`, `Option`, `Result` | 1,779, 294, 477 | everywhere | core |
| `Box` | 45 | everywhere | `std::boxed`: the import works today, the declaration in std is *new* |
| `String`, `str` | | refused already: `string` | off the lists |
| `HashMap` | 9 | everywhere | core |
| `HashSet` | 3 | everywhere | `std::collections` |
| `BTreeMap`, `BTreeSet`, `VecDeque` | 3, 2, 1 | build refuses | `std::collections` |
| `BinaryHeap` | 0 | nowhere | `std::collections` |
| `Rc`, `Weak`, `Cell`, `RefCell` | 0 | build refuses those tried | `std::rc`, `std::cell` |
| `Arc`, `Mutex`, `RwLock`, `Condvar`, `Sender`, `Receiver`, atomics | 0 | build refuses those tried | `std::sync` |
| `Duration`, `Instant` | 1, 3 | build refuses | `std::time` |
| `Ordering` | 0 | build refuses | `std::cmp` |
| `Path`, `File`, `Json`, `Regex`, `Url`, `Uuid`, `Request`, `Response`, `Error`, `Formatter` and the rest of `STD_TYPE_NAMES` | 8 | build refuses those tried | their module |
| `Map`, `OrderedMap`, `SlotMap` | 2 | nowhere | `std::map`, as today |
| `Display`, `Debug` | 5, 2 | everywhere, as far as tried | `std::fmt` |
| `Clone`, `Default` | 8, 1 | everywhere, as far as tried | `std::clone`, `std::default` |
| `PartialEq`, `Eq`, `PartialOrd`, `Ord` | 2, 0, 2, 1 | everywhere, as far as tried | `std::cmp` |
| `Iterator`, `IntoIterator` | 1, 0 | everywhere, as far as tried | `std::iter` |
| `From`, `Into`, `TryFrom`, `TryInto`, `AsRef`, `FromStr` | 5, 3, 0, 0, 0, 0 | everywhere, as far as tried | `std::convert`, `std::str` |
| `Drop`, `Fn`, `FnMut`, `FnOnce` | 4, 4, 0, 0 | everywhere, as far as tried | `std::ops` |
| `Hash`, `Hasher`, `Any` | 0 | build refuses, `@derive(Hash)` works | `std::hash`, `std::any` |
| `Copy`, `Send`, `Sync`, `Sized`, `ToString` | 3, 0, 0, 0, 1 | everywhere, as far as tried | `std::marker`, `std::string`; importing them does not compile yet |
| `Add`, `Sub`, `Mul`, `Div`, `Neg`, `Not`, `Index`, `Deref` | 5 | everywhere, as far as tried | `std::ops`; six files import `Add` already, and a UI package has its own `Div` |

A decorator argument, `@derive(Clone)`, names a trait in a place of its own and needs no import.

**How the trait files are counted.** This command lists every `.wj` file that names one of the 36 traits after `impl`,
`dyn`, `:`, `+` or `=`, outside strings, comments and `@derive` or `@auto`, where the file neither imports nor declares
that name. It prints 35 files here and none in windjammer-ecosystem, windjammer-ui and ambergate. The scan with the
resolver finds the same files, apart from the two std modules that do not parse alone.

```sh
git ls-files '*.wj' | xargs perl -0777 -ne '
  BEGIN { $t = "Add|Any|AsRef|Clone|Copy|Debug|Default|Deref|Display|Div|Drop|Eq|Fn|FnMut|FnOnce|From|FromStr"
             . "|Hash|Hasher|Index|Into|IntoIterator|Iterator|Mul|Neg|Not|Ord|PartialEq|PartialOrd|Send|Sized"
             . "|Sub|Sync|ToString|TryFrom|TryInto" }
  s/"(\\.|[^"\\])*"|\/\/[^\n]*|\@(derive|auto)\([^)]*\)//g;
  %known = ();
  while (/\buse\s+([^\n{]*(\{[^}]*\})?)/g) { $known{$_} = 1 for $1 =~ /\w+/g }
  $known{$1} = 1 while /\b(?:trait|struct|enum|type)\s+(\w+)/g;
  s/\buse\s+[^\n{]*(\{[^}]*\})?//g;
  %hit = ();
  while (/(?:\bimpl(?:<[^>]*>)?\s|\bdyn\s|(?<!:):|\+|=)\s*($t)\b(?!\s*::)/g) { $hit{$1} = 1 unless $known{$1} }
  print "$ARGV: @{[sort keys %hit]}\n" if %hit'
```
