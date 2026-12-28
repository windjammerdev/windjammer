---
status: proposal
last_verified: c3ab966c18f9
---
# Splitting `call_site_coercion.rs`

> **Proposal: not implemented.** The design of a refactor with no change in output. It starts after the four open pull
> requests in [section 6](#6-open-pull-requests-that-touch-the-file) have merged. Line numbers are those of
> `src/codegen/rust/ir_call_site/call_site_coercion.rs` at c3ab966c1.

## 1. Verdict

**The file is one method, so it cannot be split by moving methods.** Apart from its imports, its 3,775 lines are
`CodeGenerator::apply_ir_call_site_coercion`, 3,757 lines long. The recent splits of `src/auto_clone.rs`,
`src/analyzer/passthrough_inference.rs` and `src/analyzer/string_optimization.rs` moved whole methods of an `impl` block
into modules. There is no second method here to move.

The precedent that fits is `src/codegen/rust/function_formal_parameter_generation.rs`: one function of 3,126 lines became
a driver, `decide_formal`, that calls named rules in their old order. This page applies the same shape:

- a **driver** that keeps the method's name, signature and order,
- **76 rules**, each a contiguous range of today's lines, none over 170 lines,
- **11 modules by concern**, plus one for the types the rules share. A module holds rules of one concern wherever they
  run; only the driver knows the order.

The method allows this. Every boundary in [section 8](#8-rule-map) falls between two statements of the method body, and
23 local values cross a boundary ([section 4](#4-values-that-cross-a-rule-boundary)).

## 2. What the method does

It turns one generated argument (`arg_str`) into the text passed to one callee, in seven steps:

| Step | Lines | What it decides |
|------|-------|-----------------|
| 1. Prepare | 29-210 | keep a borrow the source wrote; add the clone the reuse analysis asks for |
| 2. Find the callee | 211-1065 | which of the recorded signatures is the callee's, and which refresh of it is current |
| 3. Expected type | 1066-1284 | the ownership and base type the formal expects |
| 4. Coercion kind | 1285-1933 | the `CoercionKind`, starting from `compute_coercion` and corrected by 17 rules |
| 5. Render | 1934-1935 | the kind applied to the text |
| 6. Correct the text | 1936-3771 | add or remove `&`, `&mut`, `.clone()`, `.to_string()`, `.into()` on the rendered text |
| 7. Return | 3772 | the text |

Half of the method is step 6. It reads the Rust text it has just written to decide what to change, and later rules undo
earlier ones. **The order of the rules is therefore behavior**, and the split must not change it.

It leaves early in eight places: `None` when the IR cutover is off (30), and a finished argument at 75, 246, 660, 722,
835, 2570 and 2593. The `return false` lines belong to closures.

### Callers

Four call sites in three files, all inside `src/codegen/rust/`. Each passes the result to the reconcile pass in
`src/codegen/rust/ir_call_site/mut_borrow_reconcile.rs`. The split changes none of them.

| Caller | Call |
|--------|------|
| `collect_regular_function_arguments` in `src/codegen/rust/call_expression_generation/argument_generation/regular_call_arguments.rs` | free and associated functions |
| `field_access_method_args_with_signature` and `field_access_method_args_fallback` in `src/codegen/rust/call_expression_generation/argument_generation/field_access_method_args.rs` | methods parsed as a call of a field access |
| `mc_build_method_call_arg_strings` in `src/codegen/rust/method_call_expression_generation/arguments.rs` | methods |

Three unit tests call it directly: two in `src/codegen/rust/ir_call_site/mod.rs`, one in
`src/codegen/rust/call_signature_resolution/codegen_tests.rs`.

## 3. Modules

The file stays as the driver. The modules go in a directory of the same name beside it,
`ir_call_site/call_site_coercion/`.

| Module | Concern | Rules | Lines today | Largest rule |
|--------|---------|-------|-------------|--------------|
| `prepared_argument` | the argument before any signature is chosen: source-written borrows, the reuse clone | 2 | 177 | 130 |
| `unresolved_callee` | callees with no usable signature: refuse an unregistered module function, finish a call nothing describes | 3 | 145 | 93 |
| `signature_selection` | which recorded signature is the callee's | 7 | 384 | 117 |
| `signature_refresh` | the current version of that signature: emitted formals, trait contracts, lexical identity | 4 | 323 | 141 |
| `expected_type` | the safety type the formal expects | 5 | 217 | 48 |
| `coercion_kind` | the `CoercionKind`, before any text is written | 18 | 651 | 56 |
| `rendered_borrows` | add or remove `&` and `&mut` on the rendered text | 15 | 745 | 163 |
| `rendered_clones` | add or remove `.clone()` | 9 | 497 | 170 |
| `rendered_text` | `string`, `&str` and literals: `.to_string()`, `.into()`, the borrow a text formal needs | 9 | 357 | 90 |
| `name_collisions` | callees whose bare name several functions share | 2 | 109 | 90 |
| `if_condition` | arguments inside an `if` condition whose branches read the binding again | 2 | 58 | 35 |
| `call_site` | the shared types of section 4, no rules | | | |

**Public surface.** `apply_ir_call_site_coercion` stays `pub(crate)` with the same signature. Every rule is a
`pub(super)` method of `CodeGenerator`, visible to the driver alone. Helpers that serve one module stay private to it.

**Dependencies run one way:** driver → rule modules → `call_site`. Rule modules never call each other. The shared types
have their own module, because a rule module that imported them from the driver would make a cycle with it. The driver
also keeps the calls that are already one helper call (`finish_runtime_std_call_arg`,
`enforce_call_site_ownership_contract` and the like); wrapping them would add names and no meaning.

**A rule has one of two shapes.** A rule that can finish the argument returns
`ControlFlow<String, T>`, as in `decide_formal`: `Break` where the old code returned. Any other rule changes the value it
is given: the signature, the `Slot`, the expected type, the `Plan` or the text.

## 4. Values that cross a rule boundary

| Type in `call_site` | Fields (today's names) | Created and changed by |
|---------------------|------------------------|------------|
| `CallSite` (`Copy`) | the eight parameters, `method_simple`, `receiver_is_set` | the driver; never changed |
| `Slot` | `sig`, `param_idx` | the driver, once the signature is settled (1067); replaced by `arg_under_collision` and `source_written_clone` |
| `Plan` | `prepared_arg`, `expected`, `actual`, `kind`, `thin_wrap_into_string_formal` | `initial_kind` (1285); changed by the other `coercion_kind` rules |

Before those points the driver holds `sig`, `prepared_arg` and `expected` as locals and passes them to the rules.

The rendered text, `coerced`, is a local of the driver that each text rule changes. Nine more values stay plain locals,
because at most two later rules read each one: `own`, `collecting_ref_vec`, `callee_module`, `runtime_param_type`,
`resolved_kind`, `rust_autoborrows_temp`, `callee_sig`, `arg_binding_already_rust_ref` and
`collision_blocks_autoborrow`. `lookup`, `simple`, `import_alias_resolved` and the closure `same_function` cross rules but
never leave `signature_selection`.

Fields keep the names of the locals they replace, so that the proof in section 7 needs no renaming.

## 5. Guessing the split makes visible

None of this is fixed by the split. Each item gets a module, so that a later change can remove it there.

| Site | Lines | Module |
|------|-------|--------|
| Signature looked up by the bare last segment of the callee's name (12, all in `docs/bare-name-lookup-baseline.toml`) | 233, 237 | `unresolved_callee` |
| | 354, 356 | `signature_selection` |
| | 897, 900, 901, 902 | `signature_refresh` |
| | 2744, 2750 | `name_collisions` |
| | 3608, 3648 | `rendered_borrows` |
| Signature searched for by method name (`lookup_method`, 7 calls) | 42 | `prepared_argument` |
| | 322 | `signature_selection` |
| | 880, 900, 902, 923, 935 | `signature_refresh` |
| A type recognized by the spelling `String` | 3623 | `rendered_borrows` |
| A receiver assumed to be `String` when none is known | 676 | `unresolved_callee` |
| A type recognized by a capital first letter | 1892 | `coercion_kind` |
| A numeric cast recognized by the text ` as i32`, ` as i64`, ` as u32`, ` as u64` | 1876 | `coercion_kind` |
| `None`, `true`, `false` and `move` recognized as identifiers by name | 1368-1371, 1486 | `coercion_kind` |
| The next step decided from the text just written: a leading `&` or a trailing `.clone()` | throughout 1936-3771 | the `rendered_*` modules |

The last row is the largest and no ratchet counts it: about 80 lines of the file test for a leading `&` and about 30 for
a trailing `.clone()`.

Two further finds, for the follow-ups:

- **Dead code.** The `else if !expects_mut_here && ..` branch at 2135-2146 follows `if !expects_mut_here` and can never
  run. `_sig_for_owned_literal` (323) and `let _ = pidx` (2502) have no effect.
- **The same rule written more than once.** The `impl Into<string>` rule appears three times (646-661, 2270-2284,
  3503-3517), and the removal of a stale borrow for an owned free function twice (1976-1995, 2039-2059). The test "a `Copy`
  type that is not passed by value as a scalar" is spelled out nine times.

## 6. Open pull requests that touch the file

All four must merge first. Each one merges into c3ab966c1 without a conflict in this file, alone and one after the other
in the order below. After the split each would conflict.

| Pull request | Head | Change in this file | Rule it lands in |
|--------------|------|---------------------|------------------|
| #461 | cf205d48c | 1 line added after 3192: no clone of a type parameter that cannot be cloned | `clone_param_read_again` |
| #387 | 6e74a6acb | 1 line changed at 219: a module alias counts as a same-crate callee | `refuse_unregistered_module_callee` |
| #228 | 945680d56 | 18 lines added: an early return for a source-written `&mut place` after 31, and the free function `is_user_mut_borrow` at the end | a new rule before `user_written_borrow` |
| #471 | c3583dc3f | 5 lines added, 5 removed at 40-58: a range index passed to a list formal | `user_written_borrow` |

`is_user_mut_borrow` is also called by `src/codegen/rust/ir_call_site/mut_borrow_reconcile.rs` and
`src/codegen/rust/ir_call_site/reuse_clone.rs` through the path of this file. The extraction leaves it in the driver file,
so those two files do not change. Its better home is `src/codegen/rust/expression_helpers.rs`, beside
`is_reference_expression`; that is a follow-up.

#471 had to remove five lines elsewhere in the method to stay under its line cap. Any other fix here meets the same cap
until the split lands.

When the four have merged, regenerate the rule map from the new trunk. The rules stay; the line numbers move.

## 7. Pull requests, and the proof for each

**PR 1, the extraction.** Two commits: rustfmt on this file alone (it is not rustfmt-clean today), then the extraction.
Nothing else changes: no dead code removed, no rule merged, no condition simplified. Three checks, all required:

1. **Inline the rules back.** Replace each call in the driver with the body of its rule and compare the tokens with the
   method on the base commit. The only differences allowed are braces, separators, `Break(..)` for `return Some(..)`, and
   the field access and destructuring of the section 4 types. This is the check that `decide_formal` passed. It is the
   only one that covers lines no program reaches.
2. **Same Rust out.** `scripts/codegen_equiv.sh BASE` builds the compiler at both commits, runs both on every tracked
   `.wj` file under `tests/` and `examples/`, and requires the same exit code and byte-identical Rust. Pass: `0 differ`,
   after `scripts/codegen_equiv.sh --selftest`.
3. **The merge gate.** `scripts/merge_gate.sh --full`, with no new failure against the base.

**Check 2 is not enough alone.** A coverage build of the compiler at c3ab966c1, run on the same 2,925 inputs (2,595 build and
emit Rust), never ran 401 of the method's 2,976 lines with code. **15 of the 76 rules never changed anything:**
`prefer_global_signature`, `self_type_method_signature`, `clone_for_repeated_closure`, `copy_aggregate_by_value`,
`literals_field_reads_closure_params`, `numeric_casts`, `clone_into_shared_slot`, `closure_param_borrow`,
`no_second_borrow`, `clone_for_owned_callee`, `move_owned_binding`, `no_clone_into_reference_list`, `match_arm_text`,
`str_param_into_owned_string` and `forwarded_param`. A mistake in one of them would pass check 2, so check 1 has to cover
them.

The extraction also has to move these rows. Every section total stays the same, so each new row carries a
`# ratchet-raise` marker that says so, as the split of `ir_call_site.rs` did:

| File | Today | After |
|------|-------|-------|
| `docs/architecture-allowlist.toml`, `long_files` and `long_functions` | 3775 and 3757 | both rows deleted, no new row |
| same, `get_signature_calls_by_file` | 44 | `signature_selection` 22, `signature_refresh` 6, `rendered_borrows` 6, `unresolved_callee` 4, `name_collisions` 4, `prepared_argument` 1, `rendered_clones` 1 |
| same, `signature_fallback_calls` | 7 | `signature_refresh` 5, `prepared_argument` 1, `signature_selection` 1 |
| `docs/bare-name-lookup-baseline.toml` | 12 | `signature_refresh` 4, and 2 each in `unresolved_callee`, `signature_selection`, `name_collisions`, `rendered_borrows` |
| `docs/heuristic-allowlist.toml` | 1 name match, 1 fallback | `rendered_borrows` 1, `signature_selection` 1 |
| `tests/codegen_split_module_size_test.rs` | one exception, 3,775 lines | the exception list is empty |
| `src/codegen/rust/MODULE.md` | names the oversize function | describes the driver and its modules |

The three splits named in section 1 kept their lookups in the hub file, so that no row moved. Here that would leave most
of `signature_selection` and `signature_refresh` in the driver.

**Follow-ups, one pull request each,** in this order:

2. **Dead code** of section 5. Proof: check 2, and the compiler accepts the removal.
3. **Repeated rules** of section 5 become one helper each. Proof: check 2.
4. **Rules nothing reached.** For each of the 15 rules above, add a `.wj` program that makes it act, or delete the rule. The
   sources written inside the Rust tests were not measured, so run the whole suite before a deletion.
5. **Callee identity.** The 12 bare-name lookups and 7 `lookup_method` calls read the resolved callee instead. This one
   changes behavior where two functions share a name, so each step needs a failing test first. When it is done,
   `name_collisions` has nothing left to decide.
6. **Text corrections move into the kind.** A `rendered_*` rule goes when the solver or `coercion_kind` decides the case
   before rendering. That is the direction of `docs/adr/0001-ownership-truth.md`.

## 8. Rule map

The driver calls the rules in this order. "Lines run" counts the lines with code in the range that ran at least once when
the compiler at c3ab966c1 built every input of check 2.

| # | Lines | Rule | Module | Lines run |
|---|-------|------|--------|-----------|
| 1 | 29-31 | `cutover_guard` | hub | 2 of 3 |
| 2 | 32-78 | `user_written_borrow` | `prepared_argument` | 41 of 41 |
| 3 | 79-208 | `prepare_argument` | `prepared_argument` | 94 of 95 |
| 4 | 209-210 | `method_simple` | hub | 1 of 1 |
| 5 | 211-248 | `refuse_unregistered_module_callee` | `unresolved_callee` | 26 of 26 |
| 6 | 249-323 | `initial_signature` | `signature_selection` | 62 of 62 |
| 7 | 324-367 | `prefer_shared_text_signature` | `signature_selection` | 34 of 34 |
| 8 | 368-389 | `prefer_emitted_receiver_method` | `signature_selection` | 17 of 17 |
| 9 | 390-475 | `prefer_type_qualified_method` | `signature_selection` | 71 of 71 |
| 10 | 476-592 | `prefer_global_signature` | `signature_selection` | 87 of 93 |
| 11 | 593-622 | `prefer_std_signature` | `signature_selection` | 22 of 22 |
| 12 | 623-632 | `self_type_method_signature` | `signature_selection` | 7 of 9 |
| 13 | 633-725 | `finish_unresolved_callee` | `unresolved_callee` | 62 of 73 |
| 14 | 726-822 | `refresh_method_signature` | `signature_refresh` | 62 of 74 |
| 15 | 823-836 | `keep_inline_module_literal` | `unresolved_callee` | 5 of 5 |
| 16 | 837-839 | `receiver_is_set` | hub | 2 of 2 |
| 17 | 840-980 | `refresh_free_function_signature` | `signature_refresh` | 103 of 108 |
| 18 | 981-1023 | `refresh_associated_and_key_contracts` | `signature_refresh` | 33 of 33 |
| 19 | 1024-1065 | `restore_callee_identity` | `signature_refresh` | 32 of 33 |
| 20 | 1066-1067 | `slot` | hub | 1 of 1 |
| 21 | 1068-1112 | `expected_from_signature` | `expected_type` | 30 of 40 |
| 22 | 1113-1148 | `expected_runtime_text` | `expected_type` | 31 of 33 |
| 23 | 1149-1193 | `expected_shared_borrow` | `expected_type` | 22 of 37 |
| 24 | 1194-1236 | `expected_text_or_key` | `expected_type` | 33 of 33 |
| 25 | 1237-1284 | `expected_copy_aggregate` | `expected_type` | 38 of 40 |
| 26 | 1285-1290 | `initial_kind` | `coercion_kind` | 5 of 5 |
| 27 | 1291-1312 | `clone_for_repeated_closure` | `coercion_kind` | 14 of 16 |
| 28 | 1313-1329 | `conversions_and_literals` | `coercion_kind` | 8 of 11 |
| 29 | 1330-1362 | `copy_scalar_by_value` | `coercion_kind` | 26 of 26 |
| 30 | 1363-1403 | `never_clone_copy_or_unit` | `coercion_kind` | 23 of 33 |
| 31 | 1404-1444 | `shared_slot_borrows` | `coercion_kind` | 19 of 31 |
| 32 | 1445-1477 | `into_string_and_keys` | `coercion_kind` | 20 of 21 |
| 33 | 1478-1500 | `closures_by_value` | `coercion_kind` | 13 of 14 |
| 34 | 1501-1549 | `clone_place_behind_reference` | `coercion_kind` | 28 of 33 |
| 35 | 1550-1586 | `owned_text_and_mut_reborrow` | `coercion_kind` | 27 of 29 |
| 36 | 1587-1627 | `copy_aggregate_by_value` | `coercion_kind` | 33 of 36 |
| 37 | 1628-1673 | `literals_field_reads_closure_params` | `coercion_kind` | 26 of 39 |
| 38 | 1674-1724 | `loop_and_param_bindings` | `coercion_kind` | 29 of 39 |
| 39 | 1725-1780 | `drop_copy_clones` | `coercion_kind` | 26 of 43 |
| 40 | 1781-1834 | `copy_places_by_value` | `coercion_kind` | 18 of 44 |
| 41 | 1835-1867 | `strip_clone_before_borrow` | `coercion_kind` | 20 of 22 |
| 42 | 1868-1906 | `numeric_casts` | `coercion_kind` | 24 of 30 |
| 43 | 1907-1935 | `temporaries_and_render` | `coercion_kind` | 19 of 19 |
| 44 | 1936-1972 | `contract_and_bound_refs` | `rendered_borrows` | 23 of 26 |
| 45 | 1973-1995 | `stale_free_function_borrow` | `rendered_borrows` | 17 of 17 |
| 46 | 1996-2028 | `clone_into_shared_slot` | `rendered_clones` | 14 of 28 |
| 47 | 2029-2059 | `closure_param_borrow` | `rendered_borrows` | 23 of 27 |
| 48 | 2060-2094 | `mut_and_shared_slot_borrow` | `rendered_borrows` | 26 of 31 |
| 49 | 2095-2172 | `peel_for_owned_slot` | `rendered_borrows` | 52 of 62 |
| 50 | 2173-2242 | `registry_borrow_then_peel` | `rendered_borrows` | 55 of 55 |
| 51 | 2243-2260 | `no_second_borrow` | `rendered_borrows` | 10 of 15 |
| 52 | 2261-2269 | `finish_runtime_std_call_arg` | hub | 8 of 8 |
| 53 | 2270-2284 | `into_string_formal` | `rendered_text` | 7 of 12 |
| 54 | 2285-2332 | `strip_clone_for_borrowed_slot` | `rendered_clones` | 26 of 32 |
| 55 | 2333-2502 | `clone_for_owned_callee` | `rendered_clones` | 99 of 140 |
| 56 | 2503-2538 | `strip_copy_and_mut_clones` | `rendered_clones` | 20 of 33 |
| 57 | 2539-2598 | `owned_text_literal` | `rendered_text` | 29 of 44 |
| 58 | 2599-2617 | `collision_and_borrowed_text` | `name_collisions` | 18 of 18 |
| 59 | 2618-2710 | `borrow_for_later_declared_callee` | `rendered_borrows` | 72 of 83 |
| 60 | 2711-2735 | `strip_unconfirmed_text_borrow` | `rendered_borrows` | 19 of 19 |
| 61 | 2736-2825 | `arg_under_collision` | `name_collisions` | 59 of 63 |
| 62 | 2826-2844 | `ownership_contract` | hub | 17 of 17 |
| 63 | 2845-2882 | `move_owned_binding` | `rendered_borrows` | 29 of 36 |
| 64 | 2883-2908 | `restore_reuse_clone` | `rendered_clones` | 20 of 21 |
| 65 | 2909-2998 | `borrow_for_str_formal` | `rendered_text` | 66 of 73 |
| 66 | 2999-3014 | `no_clone_into_reference_list` | `rendered_clones` | 9 of 14 |
| 67 | 3015-3041 | `match_arm_text` | `rendered_text` | 20 of 23 |
| 68 | 3042-3049 | `copy_bindings` | hub | 8 of 8 |
| 69 | 3050-3078 | `str_param_into_owned_string` | `rendered_text` | 22 of 25 |
| 70 | 3079-3082 | `recursive_owned_formal` | hub | 1 of 1 |
| 71 | 3083-3124 | `str_formal_and_literal` | `rendered_text` | 28 of 37 |
| 72 | 3125-3175 | `finalize_literals_and_keys` | `rendered_text` | 33 of 36 |
| 73 | 3176-3198 | `clone_param_read_again` | `if_condition` | 21 of 21 |
| 74 | 3199-3240 | `source_written_clone` | `rendered_clones` | 35 of 37 |
| 75 | 3241-3255 | `bare_loop_element` | `rendered_borrows` | 10 of 11 |
| 76 | 3256-3320 | `owned_formal_beats_borrow` | `rendered_borrows` | 56 of 56 |
| 77 | 3321-3347 | `demoted_or_shadowed_text` | `rendered_text` | 21 of 24 |
| 78 | 3348-3364 | `source_written_deref` | `rendered_borrows` | 8 of 12 |
| 79 | 3365-3446 | `loop_iterable_and_owned_text` | `rendered_clones` | 61 of 67 |
| 80 | 3447-3490 | `reused_binding` | `rendered_clones` | 36 of 40 |
| 81 | 3491-3501 | `deref_and_closure_helpers` | hub | 10 of 10 |
| 82 | 3502-3517 | `into_string_formal_again` | `rendered_text` | 7 of 12 |
| 83 | 3518-3552 | `forwarded_param` | `if_condition` | 20 of 30 |
| 84 | 3553-3589 | `owned_method_slot` | `rendered_borrows` | 32 of 32 |
| 85 | 3590-3752 | `resolved_slot` | `rendered_borrows` | 117 of 128 |
| 86 | 3753-3771 | `final_text_cleanup` | hub | 15 of 15 |
| 87 | 3772-3772 | `result` | hub | 0 of 0 |
