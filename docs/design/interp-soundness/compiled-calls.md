---
status: current
last_verified: e52ddf5b538b
---
# Calls of imported functions and of a field's methods

Two calls ran in the tree walker each time, inside an otherwise compiled function: a call of a function a `use` or a
module path reaches (`use crate::add`, `add(c, 1)`, `part::add(c, 1)`) and a method call on a field of a local
(`c.hits.fetch_add(..)`, `self.items.push(x)`). Each looked its names up again through the program's modules, aliases and
imports. The closure compiler now lowers both. Counters: `importcall` and `fieldrecv` (call sites compiled this way);
`nofast-importcall`, `nofast-fieldrecv` (debug builds) leave them to the walker.

## Imported functions (`resolved/expr.rs::imported_fn`)
1. Same function. The search is the walker's (`call.rs::resolve_in`, `resolve_in_module`, `follow_import`), step for
   step, for the cases it takes: a type alias of that name refuses, then the module's own function, a constant (refuses),
   an `Import::Item`, whose module is searched in the same way. A path goes through child modules and module imports; a
   first segment that is also a type refuses. Any program with two types of one name refuses, a single name too: the
   walker looks a name up by its type key there (`type_key`), so `use a::Point` then `Point(n)` is not `a`'s function
   `Point` when `a` also declares a struct `Point` and another module does too. Everything else (std
   functions, crate functions, variants, tuple structs, `drop`, `Self::`, `super::`, body `use` overlays, longer re-export
   chains than 16) returns `None`, which is the walker's own call.
2. Same call. The site compiled is the one a function of the same module gets: arguments, `&mut` parameters, frame,
   location and backtrace, declared integer result. The callee runs in its own module (`FuncDef::module`), compiled or not.
   A generic callee or one with a `self` parameter stays with the walker, as before.
3. Same time. What a name reaches is fixed once a program is loaded. The definitions change only when the REPL adds an
   item, a script loads a module on demand or a file is reloaded; `register_items` and `reload_file` drop every compiled
   body, so the next call compiles again. Under `--hot` the call is not lowered at all, because a running body would keep
   the function it was compiled with.
4. Machine code. The site is not registered for inlining (`osr::CallReg`): the loop lowering reads a callee's literal
   widths and aliases in the loop's module, which is not the callee's.

## Field receivers (`resolved/method.rs`, `Recv::Field`)
1. Which receivers. `a.b.c` whose root is a local of the function, fields only: resolving it evaluates nothing the
   program can observe, so the fallback for a program's own method that changes an argument may resolve it again.
2. Same place. The place comes from the walker's `resolve_place_in` over the function's slots (`place::resolver`, as for
   assignments), and is read as the walker reads it. A field of a local always resolves to a place.
3. Same method. The rest is the path of a local receiver: the program's method or the builtin for the value's kind, `&mut`
   self through the place, an argument the method changes by the whole call in the walker (`fallback`).

## Names the walker still resolves
`Interpreter::const_path_cache` keeps the value of a path that names a builtin constant (`Ordering::Relaxed`), and
`import_call_cache` the function a plain call in the walker reached. Each entry holds the module it was resolved in and
answers for that module only (a body `use` runs in a module of its own), and both are dropped with the call cache.
`Self::X` is never kept: it depends on the impl that runs.

Pinned by `tests/engine_parity/imported_calls.wj`, `imported_names.wj`, `imported_call_trap.wj`, `field_receivers.wj` (walker
parity, and the counters in `tests/interpreter_fast_paths_test.rs`), `tests/interpreter_const_path_cache_test.rs` (modules,
REPL), the reload tests in `src/interpreter/hot.rs` and the budget in `tests/interpreter_warm_loop_test.rs`.
