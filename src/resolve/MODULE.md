# resolve

Identity-based name resolution, run in **shadow mode** for diagnostics; the interpreter loader binds names with it, and codegen asks it four questions today: `same_crate_callee_key` (is this qualified callee a same-crate definition, through `use` aliases, `self::`, `super::`), `Lookups::constant_named` (is this bare name in a pattern a constant in scope), `Lookups::replaces_always_available` (is `println`, or `HashMap`, the program's own in this module) and, with the analyzer and `wj check`'s semantic pass, `call_facts` (does this call name a local value; which declared type is this method's receiver).

## Purpose
Every definition gets a `DefId`; every call expression resolves to a `Res`: `Def(DefId)`, `Local`,
`Prim`, `Unresolved(Reason)`, `Ambiguous(Vec<DefId>)` or (method calls on unknown receivers)
`MethodCandidates(Vec<DefId>)`. Ambiguity is an error, never a collision set.

## Inputs / outputs
- In: `&[ParsedFile]` (module path + parser `Program`). Pure; no IO, no globals.
- Out: `ResolvedProgram { collected (DefTable + scopes), calls: Vec<CallResolution>, report }`.
- Data for fact passes (ADR-0021): `fn_refs` (functions named as values), `CallResolution::{str_args, ident_args}`, `Collected::decls` (function def -> declaration), `Collected::trait_decls` (trait def -> declaration) and `ImplInfo::block` (each impl's block, with the trait its scope resolves in `trait_def`: `wj check`'s semantic index reads both).
- `std_renames`: `Program` -> `Program`, before the rest; `None` when no std name is renamed.
- `ResolveReport`: counts (resolved / method_candidates / unresolved / ambiguous, by reason) + diagnostics.

## Pipeline (files)
1. `collect.rs` - allocate defs, module scopes, impls, bodies.
2. `lookup.rs`  - scope lookup (items, `use`, alias, glob, `pub use`, `crate/self/super`), impl linking. A glob of an external crate (`use std::*`) binds its members, never the extern prelude's roots (`std`, `core`, `alloc`); a type alias's members are its target's, an external target included (`type F = std::fs::File`: `F::open` is `std::fs::File::open`).
   `lookup_walk.rs` - `Lookups`: name lookup for one pass over a program. It answers the lookups of an import cycle together and keeps every answer for the rest of the pass; the program holds none of them and stays `Sync` (docs/design/resolve-lookup-memo.md).
   `lookup_alone.rs` - what a walk remembers of its own lookups when an answer depends on where it starts.
   `meanings.rs` - everything a path can mean, std included, for the std path check: a module's own names hide its globs, a glob brings in what every module it reaches has, and a std glob what std declares.
   `constants.rs` - which `const` a bare name in a pattern denotes in a module (`constant_named`), and the enum it is a value of; codegen asks it before it takes the name for an enum's variant.
3. `paths.rs`   - callee paths: `f`, `mod::f`, `Type::assoc`, `Self::assoc`, `Trait::m`, `Enum::V`.
4. `walk.rs`    - walks bodies, tracks locals (shadowing), emits `CallResolution`s.
   `local_calls.rs` - `call_facts`: per file, the callees that name a local value (a closure, a parameter) and the declared type of each method receiver. A pass that links a call to a signature asks this first, so a call is never linked by a name that something else also has.
5. `visibility.rs` - Rust's privacy rule (`private_uses`): a private item called, imported (`use`) or re-exported (`pub use`) outside its module and that module's descendants. The one check `wj check`, `wj build` and the interpreter share (WJ0019).
6. `reexports.rs` - ADR-0040: `implicit_reexports` resolves every `use` and resolved path call a second time with the implicit child re-export rule switched off (`Walk::explicit_only`) and reports each step the two resolutions disagree on (WJ0194, with the `pub use` line that fixes it). Decided by declaration: the declaring module and its parent, never names.
7. `glob_clash.rs` - `Lookups::std_glob_clashes`: a module's own definition whose name a module-level `use std::<module>::*` also brings in (WJ0215, at the definition). `Lookups::glob_use_clashes`: a name a body uses (`walk::Walked::names`: a call, a value path, a type in its signature, a `let` annotation or a struct literal, a tuple or struct variant in a pattern) that two or more module-level globs offer, program or std, in the use's namespace (WJ0215, at the use); a name no body uses is not judged. The caller says which names a std module declares. An explicit named import beats any glob and is not judged; nor is a glob in a function body.
8. `trait_names.rs` - which trait a written trait name means where Rust has one of that name too: std's `Display`, or the `trait Display` that the program declares or imports (`TraitNames` per file, `PackageTraitNames` per build). The answer is a `DerivableTrait` or "not one of those"; the analyzer, the Rust backend, the interpreter and `wj check` decide on it and never compare the name.
9. `std_renames/` - `use std::math::sqrt as root` gives a std item another spelling, and this pass takes it back out of a parsed program: `root(x)` becomes `math::sqrt(x)`, `Dict` (`use std::map::Map as Dict`) becomes `Map`, with the plain import added. Every engine, the effect and taint passes and the type checks read programs after it (`by_std_path`; `with_renames_resolved` where the program as written is kept too), so none of them knows about renamed std names. A plain word that the module uses for something else (its own `Map`, its own `mod math`) is left to it: the std item is then spelled by its full path (`std::map::Map`). `StdReexports` + `with_std_names_resolved` do the same for a std item that a module or a dependency passes on with `pub use`.
`def.rs` / `res.rs` / `uses.rs` are data + normalization.
`prelude.rs` is the one list of names the language provides: `always_available` (usable without an import in every engine; a program that declares one takes it over, W0022) and the std types and traits the checker accepts by name. `Lookups::replaces_always_available` says whether a module has taken one over; `has_unseen_glob` whether a `*` import of something not given may have.

## Invariants
- A free name resolves through scope only; methods live in impls and never compete with free fns.
- Inherent assoc items beat trait items; two trait impls providing the same name are `Ambiguous`.
- Extension methods (an inherent impl a package adds to another package's type, `ExtensionCall`): the type's own inherent method wins; only the calling module's own package and the packages it imports (`use pkg::..`) are candidates; two is WJ0223, none (with nothing else answering) WJ0015. `wj check`, `wj build`'s gate and the interpreter's loader all read it.
- A module's own items never silently hide a std glob (`std_glob_clashes`), and no used name is silently picked among two globs' offers (`glob_use_clashes`): both are WJ0215, reported by `check::std_calls`, so `wj check`, `wj build` and the interpreter stop on it alike. Lookup itself still answers as before (the program's definition over std's, the last std glob over the others); the check is what refuses.
- Unknown-receiver method calls are filtered by name and arity only (no name heuristics beyond that).
- `Unresolved(External)` = provided outside the program (std/runtime/other crate); `NotFound` is a bug or user error.

- A module re-exports the public items of its child modules (`pub mod http_server` in `adapters/mod.wj` makes `crate::adapters::serve` the function in `http_server`), the shape the generated `mod.rs` has.
- `resolve_program_with_crates(files, crate_names)`: inside a dependency crate mounted at `crate_names`, `crate::` is that crate's root (`Collected::crate_root_of`); plain `resolve_program` has none.

- A module-dot call (`fs.write(..)` with `use std::fs`, `util.save()` for a program module) is the same call as `fs::write(..)` / `util::save()`: same `CallKind::Path`, same `Res` (`walk::module_dot_call`), only when the receiver is in scope, not a local, and the path resolves outside the program or to a function. The effect and taint passes therefore have one classification for both spellings (gate: tests/effect_spelling_test.rs, scripts/wj/effect_spelling_gate.wj).

## Owns / never decides
Owns: identity and lexical resolution. Never decides: types of expressions, ownership, codegen shape.

## Allowed imports
`crate::parser::ast`, `crate::source_map`. Not `analyzer`, `codegen`, `compiler`.

## Entry points
`resolve_program`, `module_path_from_file`; `Lookups` (names in a module's scope, for a pass over a resolved program); `collect_scopes` (the module scopes alone, for a pass that resolves paths as written, such as `check::std_calls`; `Collected::module_at`, `child_module_named` place a file or a `mod` in them); driver hook: `compiler::resolve_project_shadow`.

## Testing
`cargo test --release --test all resolve_` (core, imports, fixtures, shadow). Shadow diffs:
`docs/resolve-shadow-diffs.md` (regenerate via the ignored `write_shadow_diffs_doc` test).
