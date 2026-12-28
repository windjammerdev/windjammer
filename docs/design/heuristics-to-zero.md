---
status: proposal
last_verified: 1fbe11ea8302
---
# Heuristics to zero: every decision read from a declaration

> **Proposal: not implemented.** A plan for the whole compiler and the interpreter. The counts per family, pull request
> and file are those of `c3ab966c18f9` (`next/v0.50.0`). At `1fbe11ea8302` the programs of section 2 give the same results,
> the compiler's allow-list still sums to 646 and the interpreter has 560 sites; the missing forms of section 1 are
> measured there. The pull requests, ids and gates marked *new* do not exist yet.
> [table-driven-std-surface.md](table-driven-std-surface.md) is the finished first part of this work (the portable
> backends' std tables), and [convergence-burndown.md](../spec/convergence-burndown.md) publishes the running total.

A *heuristic site* is a place where the compiler decides something by comparing a spelling: a method is a list method
because it is called `reversed`, a type is a map because it is called `Map`, an argument is owned because the Rust text
already written for it starts with `String::from(`. The right decision is in a declaration or a solved type. The goal is
that every name is looked up **once**, against a declaration, and every later step reads the typed answer.

**In short.** There are 1,205 counted sites: 646 in the compiler's deciding directories and 559 in the interpreter.
Eleven families cover all of them, and 29 pull requests remove them. Two families, std calls and built-in types, hold
more than half. The scan does not see every guess, so the first pull request widens the scan (measured: 5,478 sites).
The compiler's guesses already make accepted programs fail, and two of them change a program's result without any message (section 2), so
those families go before the ones that only remove more sites. Three more pull requests give one rule to a program that
reuses a std name: a name imported by name is an error, an always-available name or one from a `*` import is a warning
(section 3).

## 1. The counts

Both scans use the same rules (`tests/common/heuristic_scan.rs`): a name literal that is compared or searched
(*name match*), a name literal as a match-arm pattern (*match arm*), and an identifier that contains `fallback` or
`legacy` (*fallback*). Test code is left out.

| directory | name match | match arm | fallback | total |
|---|---|---|---|---|
| `src/codegen/rust/` | 219 | 69 | 75 | 363 |
| `src/analyzer/` | 36 | 7 | 45 | 88 |
| `src/ir/` | 23 | 41 | 4 | 68 |
| `src/codegen/portable/` | 18 | 24 | 0 | 42 |
| `src/type_inference/` | 11 | 28 | 0 | 39 |
| `src/codegen/wgsl/` | 6 | 11 | 0 | 17 |
| `src/codegen/` (files directly in it) | 1 | 14 | 0 | 15 |
| `src/codegen/javascript/` | 5 | 2 | 0 | 7 |
| `src/codegen/go/` | 5 | 0 | 0 | 5 |
| `src/typing/` | 1 | 1 | 0 | 2 |
| **compiler** | **325** | **197** | **124** | **646** |
| `src/interpreter/builtins/` | 27 | 198 | 4 | 229 |
| `src/interpreter/` (files directly in it) | 36 | 95 | 24 | 155 |
| `src/interpreter/resolved/` | 22 | 39 | 13 | 74 |
| `src/interpreter/effect_port/` | 10 | 64 | 0 | 74 |
| `src/interpreter/debugger/` | 1 | 23 | 0 | 24 |
| `src/interpreter/crate_host/` | 1 | 2 | 0 | 3 |
| **interpreter** | **97** | **421** | **41** | **559** |
| **both** | **422** | **618** | **165** | **1,205** |

To repeat them:

* compiler: `cargo test --release --test all heuristic_surface_test` holds `docs/heuristic-allowlist.toml`, whose rows sum
  to 646. `wj run --interpret scripts/results/interp_results.wj heuristics --parity` counts the same directories with
  the Windjammer port of the scan and prints `parity OK`;
* interpreter: `wj run --interpret scripts/results/interp_results.wj heuristics` writes `results/interp-heuristics.json`
  (559 sites). `--verbose` prints the counts per file.

### What the scans do not count

Zero on these counters would not yet mean zero guesses. The first pull request (section 7) counts every form. At
`1fbe11ea8302` it measures:

| form | compiler | interpreter | shared modules |
|---|---|---|---|
| the three forms above | 645 | 562 | 79 |
| a name in a `matches!(x, "a" \| "b")` list, also inside `Some(..)` or a tuple | 413 | 24 | 158 |
| a name inside a larger pattern, `("insert", 0) =>` | 23 | 18 | 7 |
| a name in a list that code searches: a constant, a local or inline array, a table filled by `insert` | 669 | 187 | 993 |
| a name compared another way: `== Some("x")`, a constant, `trim_end_matches("x")`, a function that compares its argument | 31 | 166 | 6 |
| a call to a name test: `is_map_type_name`, `is_set_type_name`, `is_map_or_set_type_name`, `Type::builtin_container` | 79 | 0 | 10 |
| a search of generated Rust text for something that is no name, `ends_with(".take()")`, in `src/codegen/rust/` | 1,408 | | |
| **all forms** | **3,268** | **957** | **1,253** |

Together **5,478** sites. The shared modules are `src/stdlib_surface/`, `src/resolve/`, `src/intrinsics/`,
`src/parser/ast/` and `src/type_classification.rs`, which both engines ask. The interpreter has two more sites of the old
forms than the results file says, because a production file was left out for its name (`property_test.rs`). The families of
section 4 and the appendix hold only the first row's sites at `c3ab966c18f9`: a pull request also removes the newly
counted forms of the lists and functions it deletes, and its own row in the allow-list says how many.

Not every list is a guess: the reserved words of Go and JavaScript are data, and so are the kind names that the interpreter
prints. A call to `Type::builtin_container` is counted because it gives the families one view, which is right, but still
answers from the spelling.

Two more gaps in the gate, which the first pull request closes:

* **No pull request check holds the interpreter's number.** `COUNTED_DIRS` in `tests/heuristic_surface_test.rs` leaves
  `src/interpreter/` out, and only the scorecard reads the results file.
* **Moving a comparison out of a counted directory lowers the count and removes nothing.**

## 2. What a guess costs today

Each program below declares a name that the compiler also knows and imports nothing. It passes `wj check` without a message and
gives its own, right answer in the interpreter. The compiled path does not. A program that uses any other name in the
same place compiles and agrees.

| the program declares | compiled | the guess | removed by |
|---|---|---|---|
| `fn min(a: f64, b: f64) -> f64` with a body of its own | **prints another number**: the call becomes `f64::min` | `src/codegen/rust/call_expression_generation/function_call_generation.rs` | S5 |
| `fn assert(ok: bool)` with a body of its own | **stops the program**: the call becomes `assert!` | `src/codegen/rust/call_expression_generation/stdlib_call_generation.rs` | I1 |
| `struct Map<K, V>`, `struct SlotMap<K, V>` or `struct OrderedMap<K, V>`, used in a signature | refused: the type becomes `HashMap` or `BTreeMap` | `src/codegen/rust/types.rs` | T4 |
| `struct HashMap` or `struct HashSet` | refused: std's type is imported beside it | `src/codegen/rust/program_generation.rs` | N1 |
| `struct Signal`, used in a signature | refused: the type becomes one of a UI crate the program does not use | `src/codegen/rust/types.rs` | T4 |
| a method `reversed`, `enumerate`, or `substring` with two arguments on its own struct | refused: the list or string form is written instead | `src/codegen/rust/method_call_expression_generation/finalize.rs` | S5 |
| a method `as_str` on its own struct | refused: the call is dropped | `src/codegen/rust/method_call_expression_generation/mod.rs` | S5 |
| `trait Display` or `trait Debug` | refused: Rust's trait of that name is used beside it | `src/codegen/rust/program_generation.rs` | B1 |
| `trait Drop` with a method `drop` that returns a value | refused: the method gets the receiver of Rust's `Drop` | `src/analyzer/program_initialization.rs` (a table by name, not counted) | B1 |

The interpreter ran every one as the program says: it looks in the program's own definitions before the built-ins. No
engine says a word about the reused name, which section 3 changes: `assert`, `HashMap` and `HashSet` are always
available, so the program's own one wins **with a warning**. `min`, `Map`, `SlotMap`, `OrderedMap` and `Signal` are not
in scope without an import, so there is nothing to warn about and the build only has to call the program's own.

One guess of the interpreter did show: a value of `enum Secretary` is printed as `<redacted>` in the locals of a
failure, because its type name starts with `Secret` ([ADR-0036](../adr/0036-runtime-errors.md) documents the rule). So
the compiler's sites are mostly a question of right results, and the interpreter's of drift between the engines and of
time spent comparing strings.

## 3. The mechanism

**One lookup, one typed answer.** The resolver or the typer meets a name, finds its declaration and records what it is.
Nothing after that step may hold the spelling. Most of the parts are on trunk:

| part | on trunk | still missing |
|---|---|---|
| std methods as declarations with a rule per target | `std/rust_core.wji`, `std/enumerable.wji`, read by `src/stdlib_surface/lowering.rs` (`CoreType`, `LoweringTable`) | the Rust backend, the numeric inference and the interpreter's fast paths do not read the rows |
| which declaration a call means | `src/resolve/res.rs` (`Res`, keyed by `ExprKey`) | std is still text there: `Res::Prim(String)`, `Reason::External(String)`. *New:* `Callee`, either a definition of the program or the id of a std declaration |
| built-in calls | `src/intrinsics/mod.rs` (`Intrinsic`) | the Rust backend compares `"format"` and `"println"` again |
| decorators and derives | `src/parser/ast/decorator_kind.rs` (`DecoratorKind`, `DerivableTrait` with one entry, `Copy`) | the other built-in traits, and trait names outside a derive list |
| built-in types | `Type::Vec`, `Type::Option`, `Type::Result`, `Type::String` in `src/parser/ast/types.rs` | the same types also appear as `Custom("String")` and `Parameterized("Vec", ..)`. *New:* `StdType`, set by the resolver only when the name means std's type under the rule below |
| widths and ownership | `src/ir/numeric_facts.rs`, `src/ir/safety_type.rs`, `src/ir/coercion.rs` | emitters read them back from the Rust text |

Two answers for one name is never a silent pick: it is an error, or a warning in the two cases below. A name that finds
no declaration is an error at compile time, never a default. [ADR-0017](../adr/0017-semantic-ir-for-all-backends.md)
makes these answers part of the one typed program that every backend reads, so `Callee` and `StdType` belong to it, not
to a second table.

### When a program reuses a std name

| std's name is | the program also declares it | today |
|---|---|---|
| always available, without an import (`println`, `assert`, `Option`) | **the program's own one wins, in every engine, with a warning** that it replaces std's | no message. The compiled path still ignores an own `assert`, and refuses an own `HashMap` or `HashSet` |
| imported by name (`use std::math::sqrt`) | **an error**, fixed by renaming one or by `use std::math::sqrt as root` | `wj check` accepts it, the interpreter silently takes the program's own, and the build is refused with WJ0099, the code for a generated program that Rust rejects |
| brought in by a `*` import (`use std::math::*` and `sqrt`) | **the program's own one wins, in every engine, with a warning** that it replaces std's | both engines take the program's own, without a message |
| not imported (`Map`, `min`, `sqrt`) | no error and no warning: only one name is in scope | right in the interpreter, and wrong or refused when compiled for the names of section 2 |

A `*` import is a warning and not an error because the program did not write the name: with an error, every function
added to std would break the programs that import its module with `*`.

A `let` or a parameter that shadows a name keeps working as today, without a message. The rule compares names of one
module: a `sqrt` inside `mod m` does not clash with an import outside it. A method is not such a name. `wj check`,
`wj build` and the interpreter give the same answer, because the resolver gives it once.

**What is always available.** Each name was used in a program without an import, in `wj check`, in the interpreter and
compiled. All three accept:

* the functions `print`, `println`, `eprint`, `eprintln`, `format`, `panic`, `assert`, `assert_eq`, `assert_ne`, `todo`,
  `unreachable`, `unimplemented`, `debug`, `drop` and the test asserts (`assert_gt`, `assert_contains` and so on);
* the types `Option`, `Result`, `Vec`, `Box`, `HashMap` and `HashSet`, and the constructors `Some`, `None`, `Ok`, `Err`.

`Map`, `Set`, `OrderedMap`, `SlotMap`, `min`, `max`, `abs` and `sqrt` need an import in all three. On twelve more types
the engines disagree (section 9). Today the lists are `PRELUDE_VALUES` and `PRELUDE_TYPES` in `src/resolve/prelude.rs`,
a shorter copy in `src/check/semantic/checker.rs`, and `Intrinsic::ALL`.

**What it changes in this repository** (3,341 `.wj` files, the programs inside Rust tests, and the examples in docs):

| | `.wj` files | programs in Rust tests | examples in docs |
|---|---|---|---|
| **newly fail**: declared and imported by name | **0** | **0** | **0** |
| **newly warn**, functions | 7 | 5 | 1 |
| **newly warn**, types | 14, in 11 files | 11 | 0 |
| **newly warn**, beside a `*` import | 5 | 4 | 0 |

The seven functions are an own `assert` in five files of `tests/auto_clone/`, and an own `println` in
`examples/verified/intrinsic_user_shadow.wj` and `tests/spec/intrinsics/SPEC-INTR-009.wj`, which exist to show it. The
types are `Option` and `Result` in seven files, `Box` in three and `Vec` in one. The five beside a `*` import are web
servers in `tests/drift_corpus/` with an own `serve` and `use std::http::*`. So the error costs nothing here, and the
warning reaches 23 of 3,341 files. The count reads module-level declarations and leaves std's own files out. The
packages and games outside this repository are not counted; N3 runs `wj check` over them before the error is switched
on.

| PR | what it does |
|---|---|
| N1 | One list of always-available names, read by the checker, the resolver, the interpreter and the Rust backend. An own declaration wins over it, and over a name from a `*` import of std, and gives the warning (a new code). The automatic import of `HashMap` and `HashSet` stops when the program declares the name. Needs I1 for `assert`. |
| N2 | `use .. as` works for every std name when compiled. Today it works for types (`use std::collections::HashMap as Table`), but `use std::math::sqrt as root` is refused with WJ0002, `use std::math as m` with WJ0098, and `use std::map::Map as Dict` beside an own `Map` with WJ0099. The error may not offer a fix that does not build. |
| N3 | The error for an imported name (a new code). It shows both places, as WJ0021 does for a name declared twice, and offers both fixes. Needs N2. |

*Gate, new.* A test walks the list of N1. Every name on it runs without an import in every engine, and an own
declaration of it wins in every engine and warns. A second test does the same for the error over every function and
type std exports: the own declaration alone is accepted, without a message unless the name is always available, and
beside the import by name it is the error, and beside the `*` import of its module it wins in every engine and warns.
Both lists come from the code, so a new std name cannot be added without its cases.

**What it costs later.** Making one more std name always available makes every program that declares that name warn. A
std name that has to be imported costs a warning at most, in a program that declares it and imports its module with
`*`. So a new std name needs an import unless there is a strong reason.

**Documents and tests to change with N1 and N3**, not done in this proposal: SPEC-INTR-009 and its example (the own one
still wins, now with the warning), the "Shadowing" part of [ADR-0014](../adr/0014-surface-syntax-rust-isms.md),
[surface-syntax.md](surface-syntax.md) and [INTERPRETER.md](../INTERPRETER.md) ("a user function shadows it"),
`examples/verified/intrinsic_user_shadow.wj`, `tests/codegen_user_defined_fn_shadow_test.rs`, and Q-030 in
[OPEN_QUESTIONS.md](../spec/OPEN_QUESTIONS.md). Q-030 says the Rust target ignores such functions; an own `println`,
`format` or `debug` works today, and of the built-in functions tried only `assert` is still ignored.

## 4. The families, ranked

Ranked by sites per pull request. Section 6 gives the order to run them in, which is not the same.

| rank | family | compiler | interpreter | sites | PRs | sites per PR |
|---|---|---|---|---|---|---|
| 1 | **X** external formats, parsed once at the boundary | 42 | 122 | 164 | 3 | 55 |
| 2 | **S** std functions and methods, by their declaration | 109 | 269 | 378 | 7 | 54 |
| 3 | **T** built-in types, by identity | 195 | 100 | 295 | 6 | 49 |
| 4 | **W** internal state compared as text, and words that name no guess | 11 | 37 | 48 | 1 | 48 |
| 5 | **C** the callee's own signature, instead of a second registry | 115 | 0 | 115 | 3 | 38 |
| 6 | **I** built-in calls, by typed id | 38 | 12 | 50 | 2 | 25 |
| 6 | **R** roles and decorators, parsed once | 17 | 8 | 25 | 1 | 25 |
| 8 | **B** built-in traits, by typed id | 20 | 4 | 24 | 1 | 24 |
| 9 | **G** type parameters, by declared position | 23 | 0 | 23 | 1 | 23 |
| 10 | **E** solved facts, instead of reading the emitted Rust | 65 | 0 | 65 | 3 | 22 |
| 11 | **D** guesses about one program, and dead spellings: deleted | 11 | 7 | 18 | 1 | 18 |
| | **total** | **646** | **559** | **1,205** | **29** | |

Each site belongs to one family and one pull request. The appendix lists every file with its share.

## 5. Each family

Every family is also held by the gate of section 7. "Gate" below is what it adds to that.

### S. Std functions and methods, by their declaration (378 sites, 7 PRs)

*Mechanism.* A call that means std carries the id of the declared row. A backend asks the row for its rule. The
interpreter registers its native function under the id, and its machine code selects an operation from the id. A
program's own `reversed` has no row, so nothing can mistake it for one.

| PR | what it does | sites |
|---|---|---|
| S1 | Interpreter numbers: `src/interpreter/builtins/std_fns.rs` and `src/interpreter/u128ops.rs`. The one-argument `math::` functions are registered twice with the same names, 24 in each list, and the later list wins: the first is deleted. The rest register by row id. | 120 |
| S2 | Interpreter effects: the simulated world, the sockets and the capability gate match an operation id, not `"fs::read"`. Second names of a function (`path::exists` for `fs::exists`) become a declared re-export ([ADR-0040](../adr/0040-explicit-module-reexports.md)). | 96 |
| S3 | Interpreter fast paths and machine code (`len`, `push`, `get`, `sqrt`): the id is found once when the function is compiled. | 53 |
| S4 | Numeric inference reads the declared signature (`CoreSurface` in `src/typing/core_surface.rs`) in place of its own list of integer methods. | 28 |
| S5 | Rust backend: the special forms in `src/codegen/rust/method_call_expression_generation/` become `@rust` rules on the rows. Fixes `min`, `reversed`, `enumerate`, `substring` and `as_str` of section 2. | 31 |
| S6 | Portable, Go and JavaScript: the last `get_mut`, `entry` and `collect` forms read their row. | 19 |
| S7 | Effects, taint, arenas and spawn: a decorator on the std declaration says "receives from a channel", "is request data", "starts a thread". A struct of the program with a `body` field says nothing. | 31 |

*Tests that pin it.* `tests/std_lowering_table_test.rs`, `tests/interpreter_method_parity_test.rs`,
`tests/enumerable_rows_test.rs`, `tests/portable_emit_golden_test.rs`, `tests/effect_simulation_test.rs`,
`tests/interpreter_fallbacks_test.rs` (S3 may not lose a fast path), `tests/taint_flow_test.rs`,
`tests/arena_capability_test.rs`.

*Gate.* `every_row_is_registered_in_the_interpreter_with_the_same_mutability` and its reverse cover methods today. S1
extends both to module functions, so a function without a declaration, or the other way round, fails.

*Not a fix.* 64 of these sites are registration rows in a macro, `"math::sqrt" => |x| ..`, which the scan reads as match
arms. Writing them with a comma would lower the count and change nothing.

### T. Built-in types, by identity (295 sites, 6 PRs)

*Mechanism.* A type that means std's `Vec` is one value, `StdType::Vec`, set by the resolver. A program's own
`struct Map` stays a program type, because std's `Map` is not in scope without an import; an own `struct Option` stays one too,
with the warning of section 3; and an own `Map` beside the import never gets this far. The interpreter's values already
know the difference: a std type name is `Name::Static` and a program's is `Name::Shared` in `src/interpreter/value.rs`.
The static side becomes the typed id.

| PR | what it does | sites |
|---|---|---|
| T1 | `Custom("String")` is turned into `Type::String` where such a type is built (extern signatures, scanned runtime signatures, metadata). Its comparisons are deleted, and a debug assertion refuses the old form after that point. | 57 |
| T4 | *First user of `StdType`.* Type mapping in the Rust backend: `Map`, `OrderedMap`, `SlotMap`, `Signal`, `byte`, `unit`. Fixes the four structs of section 2. A type of a UI package is declared by that package, not by the compiler. | 21 |
| T2 | Containers in the rest of the Rust backend. `is_map_type_name` and `is_set_type_name` go too. | 48 |
| T3 | Containers in the portable types, the IR, the analyzer and float inference. | 69 |
| T5 | Interpreter values: `Option`, `Result`, `Ordering`, map entries and file metadata by id and field, not `&*e.ty == "Option"`. | 59 |
| T6 | Interpreter defaults, conversions and `collect` read the declared type's id. | 41 |

*Tests that pin it.* `tests/build_output_golden.rs` (output stays byte-identical for programs that declare no std name),
`tests/same_name_types_engine_parity_test.rs`, `tests/atomic_homonym_test.rs`, `tests/interpreter_engine_parity_test.rs`.

*Gate, new.* For every `StdType`, a program that declares a struct of that name builds and prints the same in both
engines, and warns exactly when the type is always available. The list comes from the enum, so a new type cannot be
added without its program.

### C. The callee's own signature (115 sites, 3 PRs)

*Mechanism.* `SignatureRegistry` keeps a second registry, `global_fallback`, because a `.wj` declaration says a parameter
is owned while the Rust runtime function behind it takes `&T`. Callers search both by name and then guess which one
is meant. With `Callee` there is one signature per call, and the runtime's borrow mode is a field of it.

| PR | what it does | sites |
|---|---|---|
| C1 | The scanned Rust borrow mode becomes a field on `FunctionSignature`. `get_fallback_signature` has no callers left. | 18 |
| C2 | Call sites use the resolved callee. The "skip if a local function has this name" checks and the bare-name lookups are deleted. A call whose callee was not resolved is reported; it never borrows another function's signature. | 52 |
| C3 | `global_fallback` is deleted from `src/analyzer/signature_registry.rs`. | 45 |

*Tests that pin it.* `tests/convergence_gates_test.rs`, `tests/dependency_function_homonym_test.rs`,
`tests/cross_crate_homonym_dependency_order_test.rs`, `tests/local_fn_beats_homonym_module_fn_test.rs`,
`tests/subprocess_spawn_autoborrow_test.rs`.

*Gate.* `tests/bare_name_lookup_ratchet_test.rs` already counts lookups by bare name (`docs/bare-name-lookup-baseline.toml`).
C2 and C3 bring it to zero, and the field and its methods no longer exist to be called.

### I. Built-in calls (50 sites, 2 PRs)

*Mechanism.* `Intrinsic` exists. The parser's lowering keeps the id on the call, and only when the name means the
built-in in that scope, which the interpreter (`intrinsic_for_call`) and the portable backend (`shadows_intrinsic`)
already ask. An own function of that name wins in every engine, and N1 adds the warning.

| PR | what it does | sites |
|---|---|---|
| I1 | Rust backend and analyzer: `src/codegen/rust/macro_and_string_generation.rs`, `src/codegen/rust/macro_conversion.rs` and six more match on `Intrinsic`. Fixes `assert` of section 2. | 38 |
| I2 | Interpreter: `write`, `writeln`, `matches`, `unimplemented` and the `debug_assert` group get ids. | 12 |

*Tests that pin it.* `tests/codegen_user_defined_fn_shadow_test.rs` covers part of this today and misses `assert`: it
gains one case for every entry of `Intrinsic::ALL`, in both engines: the own function runs. *Gate, new:* that loop over
`Intrinsic::ALL`. N1 adds to each case that the warning is given.

### E. Solved facts instead of emitted text (65 sites, 3 PRs)

*Mechanism.* The emitter knew the width, the ownership and the conversion before it wrote the text. It returns them with
the text in a small record, `Emitted` (*new*), and nobody searches the text for `_usize` or `String::from(`.

| PR | what it does | sites |
|---|---|---|
| E1 | Imports follow the types that were emitted, not a search of the finished file for `HashMap<`. | 14 |
| E2 | Width suffixes, owned text, `mem::take` and FFI text conversions become fields of `Emitted`. | 39 |
| E3 | `wj explain-ownership` reads the solver, and shader bindings come from the shader's declarations. | 12 |

*Tests that pin it.* `tests/build_output_golden.rs`, `tests/width_prediction_test.rs`, `tests/ffi_string_literal_arg_test.rs`,
`tests/map_stdlib_import_test.rs`, `tests/explain_ownership_test.rs`, `tests/wgsl_golden_test.rs`.

*Gate, new.* The counts see only text that spells a name, so `ends_with(".take()")` passes today. A second scan of
`src/codegen/rust/` counts every search for a piece of Rust text, starts at what it measures and may only fall. Its planted
example is one deleted check put back.

### The five small families

| PR | family | mechanism | tests that pin it | gate |
|---|---|---|---|---|
| B1 | **B** traits, 24 sites | `DerivableTrait` grows into one enum of the built-in traits. The resolver sets it, so a program's `trait Display` or `trait Drop` is its own. Whether it also warns is open (section 9). Fixes both of section 2. | `tests/trait_auto_derive_merge_test.rs`, `tests/dependency_type_derive_test.rs`, `tests/forbidden_derive_test.rs` | *new:* one program per variant that declares a trait of that name |
| G1 | **G** type parameters, 23 sites | A parameter is bound by its position in the declaration, as `CoreSurface` does. `K`, `V` and `T` mean nothing as letters. | `tests/int_inference_generic_collections_test.rs`, `tests/generic_type_propagation_test.rs` | *new:* the std rows are checked again with every type parameter renamed, and give the same types |
| R1 | **R** roles, 25 sites | `DecoratorKind` gains the test and durable decorators. A function has one role (entry, test, setup, teardown), decided when the file is read by the rule the spec gives. | `tests/codegen_main_in_lib_test.rs`, `tests/codegen_test_attribute_test.rs`, `tests/decorator_kind_gate_test.rs`, `tests/effect_durable_test.rs` | `tests/decorator_kind_gate_test.rs` covers the new kinds |
| D1 | **D** deletions, 18 sites | `Dialogue`, `SharedInt`, `Counter`, `dense`, `data`, `row`, `increment`, `decrement` and `reset` are the names some program chose for its types, fields and methods. Hardening rule 5 of `AGENTS.md` keeps such names out of the compiler. The old `config::` and `encoding::` function names in the interpreter and the switch `legacy_all_off` go with them. | the program each name was added for, as a regression test under a generic name | none beyond section 7: nothing is left to guard |
| W1 | **W** words, 48 sites | `"solver"` and `"Inferred"` are compared as their enums. In the interpreter, `fallback` mostly names a parent scope or counts slower paths, which is no guess: those get the name of what they are. | `tests/interpreter_fallbacks_test.rs`, `tests/explain_ownership_columns_test.rs` | the pull request states for each renamed word why it was not a guess |

### X. External formats (164 sites, 3 PRs)

*Mechanism.* Some strings really are the input: a target name on the command line, a manifest key, a format letter, a
file extension, a debugger command. Each format is parsed in one place into an enum, and the deciding code matches the
enum. These sites guess nothing today, so they come last in value although they rank first in sites.

| PR | what it does | sites |
|---|---|---|
| X1 | Compiler: target names, WGSL types, manifest and policy keys, format letters, `@arg` keys. | 42 |
| X2 | Interpreter std formats: file extensions to media types, durations, HTTP methods, log levels, format letters. | 63 |
| X3 | Interpreter tools: debugger commands, limits, capability modes, error kinds, and the test-only switches of `WJ_JIT_MUTANT` as one enum. | 59 |

*Tests that pin it.* `tests/multi_target_tests.rs`, `tests/wgsl_golden_test.rs`, `tests/effects_packages_test.rs`,
`tests/bug_std_mime_charset_parity_test.rs`, `tests/interpreter_builtin_mutants_test.rs`. *Gate:* the `[boundaries]` rule of
section 7. An unknown word is refused with a message that lists the known ones, never read as a default.

## 6. The order to run them in

| step | pull requests | why here |
|---|---|---|
| 0 | the gate that sees everything (section 7, first part) | otherwise later work can lower a number by moving a guess |
| 1 | I1, B1, D1, T1, S1, R1, W1, X1, X2, X3 | they need no new shared type, and I1 and B1 fix accepted programs. They can run side by side: S1 shares no file with the others, and no two share more than four |
| 1 | N1 (after I1), N2, N3 | the rule of section 3. N1 makes the engines agree, and N2 comes before N3 |
| 2 | T4, then T2, T3, T5, T6 | T4 brings `StdType` and fixes four structs |
| 3 | S5, then S4, S6, S7, S2, S3, I2, G1 | S5 brings `Callee` for std and fixes the silent `min` |
| 4 | C1, C2, C3 | need `Callee`, and touch the same call-site files as the ownership work in [ownership-decided-once.md](ownership-decided-once.md): run one at a time |
| 5 | E1, E2, E3 | easier once the facts of steps 2 to 4 are typed |
| 6 | the gate at zero (section 7, second part) | |

`min` is worth fixing before step 3 if a small repair is wanted: the rule can ask whether the program declares the
function, as its neighbours do. It is a stopgap that S5 deletes.

For the interpreter's first slice, S1 removes the most sites in one pull request (120 of 559) and needs no new
mechanism.

## 7. The gate

**First pull request: count every form.** `tests/heuristic_surface_test.rs` gets six sections more, one per form of the
second table in section 1, and `COUNTED_DIRS` gains `src/interpreter/`, `src/stdlib_surface/`, `src/resolve/`,
`src/intrinsics/`, `src/type_classification.rs` and `src/parser/ast/`. Each list of names has a row of its own, so a list can
only get shorter. Each new section starts at what it measures and may only fall, and each has a planted guess that must
fail it. The rest of `src/` gets one ceiling per file for all forms together (1,702 sites), outside the published total, so
that a comparison cannot move there. The published total goes up on that day although no guess was added, so the burn-down
keeps the old and the new total side by side.

**Last pull request: zero is the only number accepted.** The count sections leave `docs/heuristic-allowlist.toml`. Two
tables stay, both short and reviewed by hand:

* `[conventions]`: a name the language itself defines (`Ok`, `Err`, `main`), the document that defines it and the one file
  that may spell it;
* `[boundaries]` (*new*): a file that parses one external format into an enum. Such a file may not import
  `crate::parser`, `crate::analyzer` or `crate::ir`, so it can read words but cannot decide about a program.

## 8. What every pull request shows

1. The rows it lowers in `docs/heuristic-allowlist.toml` and the total in the burn-down, in the same commit. No other row rises.
2. **The gate can fail:** one deleted comparison put back makes the count fail and name the file.
3. **The declaration decides:** a changed declaration (a removed row, a flipped receiver) makes a behavior test fail.
4. **The same name in a program:** a program that declares the name this work stops guessing prints the same in both
   engines, with the warning of section 3 when std's name is always available or comes from a `*` import, and with no
   message when it is not in scope. When it failed before, the pull request says so; when it did not, it says that too.
5. `tests/build_output_golden.rs` and `tests/portable_emit_golden_test.rs` unchanged, or each changed line explained.
6. No comparison moved to another file, rewritten in a form the scan misses, or renamed to avoid a counted word.

## 9. Decisions

**Settled on 2026-12-28:**

* The published total may rise once, when the missing forms are counted: from 1,205 to 5,478. Reaching zero on the present
  counters would leave more than 4,000 sites.
* A program that reuses a std name: the rule of section 3.

**Open:**

1. **Does zero include the external formats?** Recommended: yes for deciding code, with the `[boundaries]` table for the
   parsers. Somewhere the compiler has to spell `wgsl`.
2. **`Secret` in failure output.** The prefix rule hides too much rather than too little. Recommended: keep it as a
   documented convention until std declares a `Secret` type, then read the type.
3. **The cases that the name rule does not settle:**

| case | today | recommended |
|---|---|---|
| `use std::log::*`, which brings in a `debug` | it silently replaces the always-available `debug` (ADR-0014) | the glob's one wins, with the warning; no message when both are the same function, as with `std::test::*` |
| `use std::log::debug`, by name | it replaces the always-available one (ADR-0014) | keep it, without a message: the program says what it wants |
| two imports that give one name: `use std::math::floor` and `use std::math::ceil as floor` | `wj check` accepts it, and **the engines call different functions**: `floor(2.5)` is 3 in the interpreter and 2 compiled | an error, as for a name that is imported and declared |
| an import inside a function, `use std::math::sqrt`, with an own `fn sqrt` outside it | `wj check` accepts it, and **the engines call different functions**: the program's own in the interpreter, std's when compiled. No program here does it | the same error |
| `Arc`, `Rc`, `BTreeMap`, `BTreeSet`, `VecDeque`, `Cell`, `RefCell`, `Mutex`, `RwLock`, `Duration`, `Instant` and `Ordering` without an import | `wj check` and the interpreter accept them, the build refuses | they need an import, in every engine. Then an own `struct Cell` (six `.wj` files here) gets no message. If they become always available instead, it warns |
| the built-in traits: an own `trait Display` or `trait Iterator` | the names work without an import. `wj check` accepts any trait name in a bound, even one that exists nowhere | treat them as always available: the own one wins, with the warning. An unknown trait name in a bound is an error |
| `dbg` and `vec` | the interpreter refuses `dbg(x)`, and `wj check` refuses `vec(x)`, although each is on one of today's lists | make `dbg` work in the interpreter, and take the plain name `vec` off the list: only `vec![..]` is built in |
| an own name that comes from another module or a package, `use shapes::Option` | the own one is used in both engines, without a message | keep it: the warning stands once, at the declaration |
| who sees the warning | there is none | only the package that is built: not std's own `std/log.wj`, and not a dependency |

4. **Do the 1,702 sites in the rest of `src/` go to zero too?** They hold command-line flags, file extensions, linter words
   and real guesses, and no pull request of this plan covers them. Recommended: only the real guesses, sorted out after
   step 1.

## Appendix: every file, by pull request

The sites of each row sum to the pull request's size, and all rows together to 1,205.

| PR | sites | files (sites) |
|---|---|---|
| S1 | 120 | `src/interpreter/builtins/std_fns.rs` 93, `src/interpreter/u128ops.rs` 26, `src/interpreter/builtins/num.rs` 1 |
| S2 | 96 | `src/interpreter/effect_port/sim.rs` 57, `src/interpreter/builtins/std_runtime_gaps.rs` 16, `src/interpreter/builtins/std_net.rs` 13, `src/interpreter/effect_port/sim_net.rs` 5, `src/interpreter/effect_port/mod.rs` 4, `src/interpreter/caps.rs` 1 |
| S3 | 53 | `src/interpreter/analysis.rs` 13, `src/interpreter/resolved/jit/offload.rs` 11, `src/interpreter/resolved/jit/lower_expr.rs` 9, `src/interpreter/call.rs` 4, `src/interpreter/generics.rs` 3, `src/interpreter/resolved/method.rs` 3, `src/interpreter/resolved/jit/lower_map.rs` 2, `src/interpreter/resolved/jit/ovf_elide.rs` 2, `src/interpreter/resolved/mapfast.rs` 2, `src/interpreter/resolved/compile.rs` 1, `src/interpreter/resolved/jit/bounds_elide.rs` 1, `src/interpreter/resolved/jit/pushscan.rs` 1, `src/interpreter/resolved/strfast.rs` 1 |
| S4 | 28 | `src/type_inference/int_inference/literal_inference.rs` 23, `src/ir/constraint_gen/numeric.rs` 3, `src/codegen/rust/expression_type_inference.rs` 1, `src/codegen/rust/ir_call_site/numeric_formal_casts.rs` 1 |
| S5 | 31 | `src/codegen/rust/method_call_expression_generation/std_idiom_fixups.rs` 6, `src/codegen/rust/stdlib_method_traits.rs` 6, `src/codegen/rust/collection_detection.rs` 4, `src/codegen/rust/method_call_expression_generation/finalize.rs` 4, `src/codegen/rust/method_call_expression_generation/idiom_lowering.rs` 4, `src/codegen/rust/variable_analysis/mut_inference.rs` 2, `src/codegen/rust/block_generation.rs` 1, `src/codegen/rust/call_expression_generation/function_call_generation.rs` 1, `src/codegen/rust/display_from_to_string.rs` 1, `src/codegen/rust/match_statement_generation.rs` 1, `src/codegen/rust/method_call_expression_generation/mod.rs` 1 |
| S6 | 19 | `src/codegen/portable/lower/call.rs` 10, `src/codegen/portable/lower/stmt.rs` 4, `src/codegen/go/emit/stmt.rs` 2, `src/codegen/javascript/emit/refs.rs` 2, `src/codegen/javascript/emit/fmt.rs` 1 |
| S7 | 31 | `src/ir/effect_facts/durable.rs` 10, `src/ir/taint.rs` 5, `src/analyzer/arena_escape.rs` 4, `src/analyzer/spawn_capture.rs` 4, `src/analyzer/optimization_detectors/const_smallvec_detection.rs` 3, `src/analyzer/usage_tracking/storage_tracking.rs` 2, `src/codegen/rust/program_generation.rs` 1, `src/ir/effect_facts/analysis.rs` 1, `src/ir/effects.rs` 1 |
| X1 | 42 | `src/codegen/backend.rs` 11, `src/codegen/wgsl/types.rs` 9, `src/codegen/portable/lower/fmt.rs` 6, `src/codegen/rust/item_generation.rs` 4, `src/codegen/javascript/emit/names.rs` 3, `src/codegen/wgsl/codegen.rs` 3, `src/ir/effect_facts/manifest.rs` 3, `src/codegen/go/emit/names.rs` 1, `src/codegen/rust/backend.rs` 1, `src/ir/effect_facts/policy.rs` 1 |
| X2 | 63 | `src/interpreter/builtins/std_data.rs` 33, `src/interpreter/format.rs` 11, `src/interpreter/builtins/std_sys.rs` 5, `src/interpreter/builtins/std_http_server.rs` 4, `src/interpreter/builtins/std_config.rs` 3, `src/interpreter/builtins/std_db.rs` 3, `src/interpreter/effect_port/codec.rs` 2, `src/interpreter/builtins/std_http.rs` 1, `src/interpreter/effect_port/sim_net.rs` 1 |
| X3 | 59 | `src/interpreter/debugger/script.rs` 15, `src/interpreter/debugger/render.rs` 8, `src/interpreter/resolved/jit/inline_step.rs` 7, `src/interpreter/effect_port/mod.rs` 5, `src/interpreter/limits.rs` 4, `src/interpreter/repl.rs` 4, `src/interpreter/runner.rs` 4, `src/interpreter/caps.rs` 3, `src/interpreter/resolved/formut.rs` 3, `src/interpreter/resolved/jit/lower_expr.rs` 3, `src/interpreter/debugger/mod.rs` 1, `src/interpreter/resolved/jit/inline_pure.rs` 1, `src/interpreter/resolved/osr.rs` 1 |
| T1 | 57 | `src/analyzer/signature_registry.rs` 6, `src/codegen/rust/data_structure_generation.rs` 6, `src/codegen/rust/trait_derivation.rs` 5, `src/codegen/rust/expression_type_inference.rs` 4, `src/codegen/rust/let_statement_generation.rs` 3, `src/codegen/rust/assignment_statement_generation.rs` 2, `src/codegen/rust/function_extern_generation.rs` 2, `src/codegen/rust/function_generation_prepare/environment.rs` 2, `src/codegen/rust/statement_generation.rs` 2, `src/analyzer/optimization_detectors/defer_drop_detection.rs` 1, `src/analyzer/parameter_analysis.rs` 1, `src/codegen/portable/ty.rs` 1, `src/codegen/rust/call_expression_generation/function_call_generation.rs` 1, `src/codegen/rust/collection_detection.rs` 1, `src/codegen/rust/display_from_to_string.rs` 1, `src/codegen/rust/expression_generation.rs` 1, `src/codegen/rust/function_formal_parameter_generation.rs` 1, `src/codegen/rust/function_generation_prepare/text_formal_callees.rs` 1, `src/codegen/rust/generator/borrowed_to_owned.rs` 1, `src/codegen/rust/ir_call_site/call_site_coercion.rs` 1, `src/codegen/rust/method_call_expression_generation/finalize.rs` 1, `src/codegen/rust/method_call_expression_generation/idiom_lowering.rs` 1, `src/codegen/rust/signature_promotion/call_site_resolution.rs` 1, `src/codegen/rust/stdlib_signature_specialization.rs` 1, `src/codegen/rust/string_analysis.rs` 1, `src/codegen/rust/string_utilities.rs` 1, `src/codegen/rust/struct_field_coercion.rs` 1, `src/codegen/rust/type_classification_utilities.rs` 1, `src/codegen/rust/types.rs` 1, `src/ir/effect_facts/durable.rs` 1, `src/ir/explain/moves.rs` 1, `src/ir/formal_predicates.rs` 1, `src/ir/node.rs` 1, `src/typing/core_surface.rs` 1 |
| T2 | 48 | `src/codegen/rust/let_statement_generation.rs` 7, `src/codegen/rust/enumerable_lowering.rs` 4, `src/codegen/rust/function_generation_prepare/runtime_forwarding.rs` 4, `src/codegen/rust/pattern_generation.rs` 4, `src/codegen/rust/recursive_struct_layout.rs` 4, `src/codegen/rust/data_structure_generation.rs` 3, `src/codegen/rust/function_formal_parameter_generation.rs` 2, `src/codegen/rust/function_generation_prepare/param_projection_usage.rs` 2, `src/codegen/rust/return_statement_generation.rs` 2, `src/codegen/rust/stdlib_method_traits.rs` 2, `src/codegen/rust/type_classification_utilities.rs` 2, `src/codegen/rust/variable_analysis/iteration_borrow_dispatch.rs` 2, `src/codegen/rust/block_generation.rs` 1, `src/codegen/rust/call_expression_generation/argument_generation/regular_call_arguments.rs` 1, `src/codegen/rust/call_expression_generation/function_call_generation.rs` 1, `src/codegen/rust/expression_generation.rs` 1, `src/codegen/rust/function_formal_parameter_generation/ownership_mode.rs` 1, `src/codegen/rust/method_call_expression_generation/finalize.rs` 1, `src/codegen/rust/method_call_expression_generation/receiver.rs` 1, `src/codegen/rust/self_analysis.rs` 1, `src/codegen/rust/statement_generation.rs` 1, `src/codegen/rust/string_utilities.rs` 1 |
| T3 | 69 | `src/codegen/portable/ty.rs` 14, `src/ir/explain/moves.rs` 11, `src/ir/effect_facts/durable.rs` 7, `src/codegen/portable/lower/arena.rs` 5, `src/type_inference/float_inference/type_helpers.rs` 5, `src/ir/node.rs` 3, `src/type_inference/int_inference/literal_inference.rs` 3, `src/analyzer/arena_escape.rs` 2, `src/analyzer/optimization_detectors/const_smallvec_detection.rs` 2, `src/analyzer/self_dispatch_for_loops.rs` 2, `src/analyzer/type_checking.rs` 2, `src/codegen/portable/prelude.rs` 2, `src/ir/effects.rs` 2, `src/analyzer/cache_locality.rs` 1, `src/analyzer/generic_analysis.rs` 1, `src/analyzer/mutation_detection.rs` 1, `src/analyzer/passthrough_inference.rs` 1, `src/analyzer/usage_tracking/operation_tracking.rs` 1, `src/ir/coercion.rs` 1, `src/ir/expr_static_type.rs` 1, `src/ir/receiver_type.rs` 1, `src/type_inference/float_inference/solve_constraints.rs` 1 |
| T4 | 21 | `src/codegen/rust/types.rs` 8, `src/codegen/rust/call_expression_generation/function_call_generation.rs` 3, `src/codegen/rust/function_generation_prepare/runtime_forwarding.rs` 2, `src/codegen/rust/import_generation/stdlib_imports.rs` 2, `src/codegen/rust/trait_derivation.rs` 2, `src/codegen/rust/function_generation_prepare/owned_mut_facade.rs` 1, `src/codegen/rust/let_statement_generation.rs` 1, `src/codegen/rust/program_generation.rs` 1, `src/codegen/rust/statement_generation.rs` 1 |
| T5 | 59 | `src/interpreter/builtins/option.rs` 10, `src/interpreter/builtins/std_sys.rs` 6, `src/interpreter/builtins/mod.rs` 5, `src/interpreter/call.rs` 5, `src/interpreter/eval_expr.rs` 3, `src/interpreter/failure_locals.rs` 3, `src/interpreter/generics.rs` 3, `src/interpreter/ops.rs` 3, `src/interpreter/resolved/jit/lower_map.rs` 3, `src/interpreter/resolved/matching.rs` 3, `src/interpreter/builtins/channel.rs` 2, `src/interpreter/runner.rs` 2, `src/interpreter/value.rs` 2, `src/interpreter/builtins/arena.rs` 1, `src/interpreter/builtins/map.rs` 1, `src/interpreter/builtins/seq.rs` 1, `src/interpreter/builtins/std_http.rs` 1, `src/interpreter/builtins/std_http_server.rs` 1, `src/interpreter/builtins/std_net.rs` 1, `src/interpreter/builtins/std_proc.rs` 1, `src/interpreter/crate_host/wire.rs` 1, `src/interpreter/eval_stmt.rs` 1 |
| T6 | 41 | `src/interpreter/builtins/seq.rs` 11, `src/interpreter/defaults.rs` 9, `src/interpreter/coerce.rs` 7, `src/interpreter/builtins/json_codec.rs` 4, `src/interpreter/builtins/time.rs` 3, `src/interpreter/from_impls.rs` 3, `src/interpreter/crate_host/sig.rs` 1, `src/interpreter/host_bridge.rs` 1, `src/interpreter/resolved/expr.rs` 1, `src/interpreter/resolved/formut.rs` 1 |
| W1 | 48 | `src/interpreter/engine.rs` 8, `src/interpreter/resolved/method.rs` 6, `src/interpreter/runner.rs` 5, `src/codegen/rust/variable_analysis/collection_element_inference.rs` 4, `src/interpreter/resolved/jit/osr.rs` 4, `src/interpreter/type_keys.rs` 3, `src/ir/explain/params.rs` 3, `src/interpreter/call.rs` 2, `src/interpreter/place.rs` 2, `src/interpreter/resolved/mod.rs` 2, `src/ir/signature_bridge.rs` 2, `src/codegen/rust/generator/param_ownership.rs` 1, `src/interpreter/compiled_facts.rs` 1, `src/interpreter/intrinsics.rs` 1, `src/interpreter/loader.rs` 1, `src/interpreter/register.rs` 1, `src/interpreter/resolved/island.rs` 1, `src/ir/shadow.rs` 1 |
| C1 | 18 | `src/codegen/rust/signature_promotion/call_site_resolution.rs` 6, `src/codegen/rust/ir_call_site/numeric_formal_casts.rs` 3, `src/codegen/rust/ir_call_site/cross_crate_and_text_peels.rs` 2, `src/codegen/rust/method_call_expression_generation/signature_resolution.rs` 2, `src/codegen/rust/stdlib_method_traits.rs` 2, `src/codegen/rust/function_generation_prepare/runtime_forwarding.rs` 1, `src/codegen/rust/ir_call_site/call_site_coercion.rs` 1, `src/codegen/rust/runtime_signatures.rs` 1 |
| C2 | 52 | `src/codegen/rust/call_expression_generation/function_call_generation.rs` 12, `src/codegen/rust/signature_promotion/call_site_resolution.rs` 11, `src/codegen/rust/ir_call_site/numeric_formal_casts.rs` 10, `src/codegen/rust/call_expression_generation/argument_generation/field_access_method_args.rs` 6, `src/codegen/rust/function_generation_prepare/call_site_signature_queries.rs` 5, `src/codegen/rust/function_generation_prepare/explicit_clone_forwarding.rs` 3, `src/codegen/rust/method_call_expression_generation/arguments.rs` 2, `src/codegen/rust/call_expression_generation/argument_generation/mod.rs` 1, `src/codegen/rust/call_expression_generation/argument_generation/regular_call_arguments.rs` 1, `src/codegen/rust/call_expression_generation/trait_call_generation.rs` 1 |
| C3 | 45 | `src/analyzer/signature_registry.rs` 45 |
| I1 | 38 | `src/codegen/rust/macro_and_string_generation.rs` 12, `src/codegen/rust/macro_conversion.rs` 10, `src/codegen/rust/expression_type_inference.rs` 6, `src/analyzer/parameter_analysis.rs` 5, `src/codegen/rust/intrinsic_lowering.rs` 2, `src/analyzer/optimization_detectors/string_optimization_detection.rs` 1, `src/codegen/rust/call_expression_generation/stdlib_call_generation.rs` 1, `src/codegen/rust/string_analysis.rs` 1 |
| I2 | 12 | `src/interpreter/eval_expr.rs` 9, `src/interpreter/resolved/expr.rs` 1, `src/interpreter/resolved/mapfast.rs` 1, `src/interpreter/resolved/strfast.rs` 1 |
| R1 | 25 | `src/codegen/rust/function_wrapping_generation.rs` 4, `src/codegen/rust/program_generation.rs` 4, `src/interpreter/runner.rs` 2, `src/codegen/go/emit/items.rs` 1, `src/codegen/go/emit/names.rs` 1, `src/codegen/javascript/emit/items.rs` 1, `src/codegen/rust/function_generation_body.rs` 1, `src/codegen/rust/function_generation_prepare/environment.rs` 1, `src/codegen/rust/function_generation_signature.rs` 1, `src/codegen/rust/function_self_helpers.rs` 1, `src/codegen/wasm_component_generator.rs` 1, `src/interpreter/call.rs` 1, `src/interpreter/crate_host/sig.rs` 1, `src/interpreter/failure_locals.rs` 1, `src/interpreter/register.rs` 1, `src/interpreter/resolved/compile.rs` 1, `src/interpreter/resolved/mod.rs` 1, `src/ir/effect_facts/analysis.rs` 1 |
| B1 | 24 | `src/codegen/rust/program_generation.rs` 10, `src/codegen/rust/item_generation.rs` 4, `src/codegen/rust/trait_derivation.rs` 4, `src/analyzer/module_analysis.rs` 2, `src/interpreter/builtins/option.rs` 2, `src/interpreter/register.rs` 2 |
| G1 | 23 | `src/codegen/rust/ir_call_site/numeric_formal_casts.rs` 8, `src/codegen/rust/expression_type_inference.rs` 3, `src/codegen/rust/method_call_expression_generation/arguments.rs` 3, `src/type_inference/float_inference/type_helpers.rs` 3, `src/type_inference/int_inference/literal_inference.rs` 3, `src/codegen/rust/variable_analysis/collection_element_inference.rs` 2, `src/typing/core_surface.rs` 1 |
| E1 | 14 | `src/codegen/rust/program_generation.rs` 11, `src/codegen/rust/generator/path_qualification.rs` 2, `src/codegen/rust/macro_conversion.rs` 1 |
| E2 | 39 | `src/codegen/rust/statement_generation.rs` 6, `src/codegen/rust/call_expression_generation/trait_call_generation.rs` 4, `src/codegen/rust/string_utilities.rs` 4, `src/codegen/rust/call_expression_generation/function_call_generation.rs` 3, `src/codegen/rust/data_structure_generation.rs` 3, `src/codegen/rust/method_call_expression_generation/finalize.rs` 3, `src/codegen/rust/expression_generation.rs` 2, `src/codegen/rust/call_expression_generation/argument_generation/regular_call_arguments.rs` 1, `src/codegen/rust/call_site_borrow.rs` 1, `src/codegen/rust/expression_utilities.rs` 1, `src/codegen/rust/function_formal_parameter_generation.rs` 1, `src/codegen/rust/function_formal_parameter_generation/emitted_formal.rs` 1, `src/codegen/rust/function_generation_prepare/call_site_signature_queries.rs` 1, `src/codegen/rust/generator/reuse_clones.rs` 1, `src/codegen/rust/ir_call_site/mut_borrow_reconcile.rs` 1, `src/codegen/rust/ir_call_site/registry_and_runtime_std_args.rs` 1, `src/codegen/rust/ir_call_site/reuse_clone.rs` 1, `src/codegen/rust/let_statement_generation.rs` 1, `src/codegen/rust/macro_and_string_generation.rs` 1, `src/codegen/rust/method_call_expression_generation/arguments.rs` 1, `src/codegen/rust/method_call_expression_generation/idiom_lowering.rs` 1 |
| E3 | 12 | `src/ir/explain/emitted.rs` 7, `src/codegen/wgsl/shader_metadata.rs` 5 |
| D1 | 18 | `src/codegen/rust/codegen_helpers.rs` 3, `src/codegen/wasm_component_generator.rs` 3, `std_legacy.rs` 3 (split since by what its functions do), `src/codegen/rust/statement_generation.rs` 2, `src/interpreter/builtins/mod.rs` 2, `src/interpreter/builtins/std_config.rs` 2, `src/analyzer/optimization_detectors/struct_mapping_detection.rs` 1, `src/codegen/rust/ir_cutover_config.rs` 1, `src/type_inference/struct_field_registry.rs` 1 |
