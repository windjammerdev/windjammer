---
status: current
last_verified: e52ddf5b538b
---
# Resolver lookups keep their answers (`Lookups`)

## The cost

`Lookups::lookup_in_module` answers "what does `name` mean in `module`" through the module's items, its explicit
`use` lines and its glob imports. A glob import is resolved by looking up the first segment of its path, then the name in
the module it reaches, which can glob further modules, and so on. The walk is cycle-guarded by a stack of the lookups that
are running (so a ring of globs ends). When nothing else is kept, every path through a ring of `k` modules that glob each
other is walked again: the work is factorial in `k`. `wj test --interpret` of a test file with five `use m::*` lines over
such modules took minutes, because `visibility::private_uses` looks up every `use` once per module.

Keeping only the answers that no cycle cut touched does not help: in a full ring every inner answer is cut by a lookup
that is still running.

## What is kept

A lookup is a *key*: (module, name, namespace, `skip_outside_globs`). The memo files each answer under its key and
`explicit_only`. Both flags change what a lookup may answer, so an answer found under one setting is never given under the
other:

- `skip_outside_globs` is set while the module part of a path written from `crate`, `self` or `super` is resolved. Such a
  segment names a module of the program, so a glob of an outside crate (`use std::test::*`) does not answer it.
- `explicit_only` turns the implicit child re-export rule off (ADR-0040).

## Who keeps it

One pass over the program does: linking the impls, checking the imports and bodies, the privacy check, binding the
interpreter's imports, and so on. A pass makes a `Lookups` from the `Collected` program and asks it; when the pass ends,
the answers go with it. Name lookup exists only on `Lookups`, so a pass cannot ask the program without keeping answers.

- The program itself holds no memo. `Collected` has no interior mutability and is `Sync`, and the interpreter shares a
  resolved program between the threads of a run (`src/interpreter/parse_share.rs` pins that at compile time).
- `Lookups` borrows the program, so nothing can add a scope while its answers are in use, and no step has to clear them.
- `explicit_only` and `skip_outside_globs` are fields of the `Walk`, the state one lookup passes down.

The passes do not share answers with each other: each one computes the lookups it needs once.

## The rule

Answering a key reads other keys: the path segments of its named imports (`use crate::a::g` reads `g` in `a`), the path of
each glob import, and the name in every module that a glob reaches. A lookup that is not in a cycle of such reads is kept
as soon as it is done. Lookups that need each other's answers (ring members that glob each other) are answered together, in
`src/resolve/lookup_walk.rs`:

1. The first of them to start is the *head*. A lookup that reaches one that is still running is *cut* there: it takes
   the answer assumed for it, at first nothing, and records how far down the stack the cut was.
2. A lookup that was cut below itself waits. The rest of the walk uses its answer, but it is not kept yet. When a lookup
   waits, the ones that finished inside of it depend on whatever it depends on.
3. When the head is done, it is run again with the answers of the last run assumed, until a run gives the answers it
   assumed. For globs that is one run to find the names and one to confirm them. Then the whole cycle is kept at once.

## Answers that depend on the start

The meaning of a lookup is the answer of a walk of its own, with cuts and nothing kept. For globs that is the settled
answer: a glob only adds names. Three things can take names away again, so that members of one cycle can disagree:

- a path (`use m::x`) that goes through a name of the cycle itself: what it finds hides the globs of its module;
- the first name of a path, which is looked up in the root when its module has nothing. The settled answer is the same
  only when the root's answer needs nothing of the cycle (`root_gives_the_same`);
- an item of a child module, which counts only when nothing else is found (ADR-0040).

When a cycle has one of these, or never settles, its head is walked on its own and only its answer is kept, with the set
of lookups it met. Inside one of those the answer does not hold and is not used.

An answer that holds a definition of the program does not also hold the name of something outside of it (`use std::fs::*`
names everything, so a ring with such a glob would find both or only one, depending on the start). Every caller takes the
definition, and in the generated Rust two globs that both have the name are an error where it is used. The rule holds for
the names on the way too: with `pub mod a` and `pub use outer::a` in one module, `a::f` is looked for in the program's
`a` only, and `use a::missing` is reported even when an outside glob beside `a` might have an `a::missing`. This is the
only difference from a resolver that keeps nothing and answers with both.

## What a cycle answers

Each module is answered from its own start. So its answer does not depend on which module was asked before (short of the
limit below), but two modules of one cycle can get different ones. `e`, `f` and `z` define `g` here:

| Imports | `g` in the first | `g` in the second |
|---|---|---|
| the root globs `a`, then `b`, which defines `g`; `a` has `use crate::g` | root: `b::g` | `a`: `b::g` |
| `a` globs `b` and `f`; `b` has `use crate::a::g` and globs `a` and `e` | `a`: `e::g` and `f::g`, ambiguous | `b`: `f::g` |
| `m` has `use crate::q::g` and globs `e`; `q` globs `m` and `std::collections` | `m`: `std::collections::g` | `q`: `e::g` |
| the same, with a child module `sub` of `q` that defines `g` in place of the outside glob | `m`: `q::sub::g` | `q`: `e::g` |
| `m` has `use crate::q::g` and globs `e`; `q` has `use crate::m::g` and globs `f` | `m`: `f::g` | `q`: `e::g` |
| `c` has `use crate::h::g` and globs `z`; `h` globs `c` | `c`: `z::g` | `h`: `z::g` |

In the last two rows a named import leads back only to itself, and the answer is the glob it would hide. The resolver
reports neither import: `wj check` and the interpreter accept both programs, and the compiled build refuses both. When
nothing in the cycle has the name, the import is reported as unresolved.

## The limit

A ring of `n` has on the order of `n!` paths, so a walk on its own remembers its answers too
(`src/resolve/lookup_alone.rs`). Such an answer depends on what is running, but only on the lookups it reached: it holds
again when the ones it was cut at are running and none of those it went through is. That leaves at most one answer for
each set of running lookups, `2^n` and not `n!`.

That can still take long, so the walk may run `ALONE_LIMIT` lookups. Past that the settled answer of the cycle is kept for
all its members. The two are the same when only one definition of the name is in reach and no module path goes through the
cycle. Otherwise the settled answer can differ from the module's own, can depend on which module was asked first, and can
miss a definition that the module's own walk finds. It takes a dense tangle, but not a large one: six modules with three
globs at most, some of them by paths through each other (`use m0::m3::*`) and one of `std`, are enough.

## The bound

`LookupMemo::computed` counts lookups computed (not answered from the memo or from their cycle). The table is the pass that
resolves imports and bodies.

| Program | Lookups | Growth |
|---|---|---|
| a root that globs a full ring of 4, 7, 8 or 16 modules, every name in it resolved | 17, 29, 33, 65 | linear |
| the same ring of 7 or 8, only the head of a cycle kept | 79, 102 | quadratic |
| the same ring of 7, only answers that no cut touched kept | 15665 | factorial |
| the same ring of 7, nothing kept | 223165 | factorial |
| `g` in the top module of a chain of `l` diamonds, each with a cycle through a named import (`2^l` paths) | `15 l + 3` | linear |
| `g` in every module of that chain | `21 l + 3` | linear |

A module with `k` globs written as sibling files name each other (`use m1::*`) takes work quadratic in `k`: the first name
of each path is looked up in the module itself, through its other globs.

## The tests

In `src/resolve/lookup_walk.rs`:

- `a_ring_of_glob_imports_is_resolved_in_work_bounded_by_its_size`: at most 8 lookups a module for a ring of 7.
- `a_name_that_depends_on_where_its_lookup_starts_is_bounded_too`: a ring of 16 with a named import through it, and one
  with a child item.
- `shared_answers_are_the_answers_of_a_walk_on_its_own`: random programs, some with `std` imports, every name in every
  module, against a walk with nothing kept and against the opposite order of asking.
- `programs_that_once_had_another_answer_when_answers_were_shared`: four programs that a wider search found.

In `lookup_order_tests.rs` beside it, where each answer is compared with the one the module has when it is asked first,
and again when it is asked a second time:

- Order: `a_cycle_through_a_named_import_answers_every_module_the_same_in_every_lookup_order` (seven modules, all 5040
  orders), `small_cycles_through_a_named_import_answer_the_same_in_every_lookup_order` (rows two to six of the table above,
  every order),
  `a_cycle_that_grows_through_an_item_of_a_child_module_answers_the_same_in_every_lookup_order` and
  `seeded_programs_answer_every_module_the_same_in_every_lookup_order` (generated programs, each module asked
  first).
- Answers: `a_named_import_of_the_root_that_globs_its_module_finds_the_other_glob`,
  `an_import_named_like_the_start_of_its_own_path_has_an_answer`,
  `an_import_a_module_does_not_have_is_not_excused_by_an_outside_glob_beside_it`,
  `two_globs_into_a_ring_stay_ambiguous_from_every_member`,
  `an_item_of_a_ring_member_hides_its_globs_and_one_definition_reached_twice_is_one_answer` and
  `a_ring_with_outside_globs_answers_one_outside_name_from_every_member`.
- Key: `an_answer_kept_under_one_setting_is_not_given_under_the_other` and
  `a_walk_of_its_own_keeps_the_setting_it_was_asked_under` (`skip_outside_globs` and `explicit_only`).
- Work: `doubling_a_ring_of_glob_imports_doubles_the_work`,
  `a_chain_of_diamonds_with_a_cycle_on_every_level_is_resolved_in_linear_work` and
  `a_module_with_many_sibling_globs_is_resolved_in_quadratic_work`.

`tests/resolve_glob_hang_gate_test.rs` runs `wj test` on seven modules that glob the ones before them, with a time limit,
and `a_std_path_through_a_ring_of_globs_is_judged` (`tests/std_path_capabilities_test.rs`) checks a ring of 24 modules.
